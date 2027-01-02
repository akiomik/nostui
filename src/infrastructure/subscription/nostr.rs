use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use futures::{
    future::pending,
    stream::{self, BoxStream, FuturesUnordered},
    StreamExt,
};
use nostr_sdk::prelude::*;
use tears::SubscriptionSource;
use tokio::sync::{broadcast::error::RecvError, mpsc, RwLock};
use tokio::time::{sleep_until, Instant};

use crate::domain::nostr::feed_filter::{
    home_feed_filters, home_load_more_filter, mention_feed_filters, mention_load_more_filter,
    user_feed_filters, user_load_more_filter, with_own_pubkey,
};
use crate::domain::nostr::FeedKind;
use crate::model::nostr_gateway::{CommandError, Connections, Message, NostrCommand, PublishId};

/// How long the relays are given to answer with the contact list before the home feed is
/// started without it.
const CONTACT_LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the other relays are given once the first has sent a contact list later than
/// that: they tend to come back together, and this one may hold an old list.
const LATE_CONTACT_LIST_GRACE: Duration = Duration::from_secs(2);

/// The search for the user's latest contact list.
///
/// A subscription rather than a fetch, since nostr-sdk sends it again to a relay that
/// connects later. So a list is found whenever a relay that has one is reached.
#[derive(Debug)]
struct ContactListSearch {
    subscription_id: SubscriptionId,
    pubkey: PublicKey,
    /// Relays that have not said yet whether they have one.
    unanswered: HashSet<RelayUrl>,
    latest: Option<Event>,
}

impl ContactListSearch {
    /// Take a notification that belongs to the search, or hand it back.
    fn take(&mut self, notification: ClientNotification) -> Option<ClientNotification> {
        match &notification {
            ClientNotification::Event {
                subscription_id, ..
            } if *subscription_id == self.subscription_id => None,
            ClientNotification::Message { relay_url, message } => match message.as_ref() {
                RelayMessage::Event {
                    subscription_id,
                    event,
                } if **subscription_id == self.subscription_id => {
                    self.consider(event);
                    None
                }
                RelayMessage::EndOfStoredEvents(subscription_id)
                | RelayMessage::Closed {
                    subscription_id, ..
                } if **subscription_id == self.subscription_id => {
                    self.unanswered.remove(relay_url);
                    None
                }
                _ => Some(notification),
            },
            _ => Some(notification),
        }
    }

    fn consider(&mut self, event: &Event) {
        if event.pubkey != self.pubkey || event.kind != Kind::ContactList {
            return;
        }
        // Events sort newest first.
        if self.latest.as_ref().is_none_or(|latest| event < latest) {
            self.latest = Some(event.clone());
        }
    }

    fn followings(&self) -> Option<Vec<PublicKey>> {
        self.latest
            .as_ref()
            .map(|event| event.tags.public_keys().collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    /// The first attempt to connect has not ended yet.
    Connecting,
    Connected,
    Down,
}

/// What is known of the connection to each relay.
#[derive(Debug, Default, PartialEq, Eq)]
struct Links(HashMap<RelayUrl, Link>);

impl Links {
    fn observe(&mut self, url: RelayUrl, status: RelayStatus) {
        match status {
            RelayStatus::Connected => {
                self.0.insert(url, Link::Connected);
            }
            // One that is being tried again is still down: otherwise the screen would say
            // that things are looking up at every attempt.
            RelayStatus::Initialized | RelayStatus::Pending | RelayStatus::Connecting => {
                self.0.entry(url).or_insert(Link::Connecting);
            }
            RelayStatus::Disconnected
            | RelayStatus::Terminated
            | RelayStatus::Banned
            | RelayStatus::Sleeping
            | RelayStatus::Shutdown => {
                self.0.insert(url, Link::Down);
            }
        }
    }

    fn count(&self) -> Connections {
        let of = |link| self.0.values().filter(|held| **held == link).count();

        Connections {
            connecting: of(Link::Connecting),
            connected: of(Link::Connected),
            down: of(Link::Down),
        }
    }
}

/// The subscriptions nostui wants to have, whichever relays are there to have them.
///
/// nostr-sdk subscribes again on a relay that comes back, but only to what that relay was
/// subscribed to: asked while a relay is down, it drops the request for that relay and
/// keeps no trace of it. A tab opened then would stay empty (#518).
#[derive(Debug)]
struct Subscriptions {
    client: Client,
    wanted: HashMap<SubscriptionId, Filter>,
    /// What the relays have answered to each subscription not yet answered by all of them:
    /// that there is no more, or why they refuse it.
    unanswered: HashMap<SubscriptionId, HashMap<RelayUrl, Result<(), String>>>,
}

impl Subscriptions {
    fn new(client: Client) -> Self {
        Self {
            client,
            wanted: HashMap::new(),
            unanswered: HashMap::new(),
        }
    }

    /// Subscribe on every relay that is there now, and on the others once they are.
    async fn add(&mut self, filter: Filter) -> SubscriptionId {
        let id = SubscriptionId::generate();
        self.wanted.insert(id.clone(), filter.clone());
        self.unanswered.insert(id.clone(), HashMap::new());
        match self.client.subscribe(filter).with_id(id.clone()).await {
            Ok(output) => {
                for (url, error) in output.failed {
                    log::info!("Subscribing on {url} later: {error}");
                }
            }
            Err(e) => log::error!("Failed to subscribe: {e}"),
        }

        id
    }

    async fn remove(&mut self, id: &SubscriptionId) {
        self.wanted.remove(id);
        self.unanswered.remove(id);
        match self.client.unsubscribe(id).await {
            Ok(_) => log::info!("Unsubscribed from {id:?}"),
            Err(e) => log::warn!("Failed to unsubscribe from {id:?}: {e}"),
        }
    }

    /// Take note of a relay that has sent all it had for a subscription, or closed it.
    fn observe(&mut self, notification: &ClientNotification) {
        let ClientNotification::Message { relay_url, message } = notification else {
            return;
        };
        match message.as_ref() {
            RelayMessage::EndOfStoredEvents(id) => {
                if let Some(answers) = self.unanswered.get_mut(id.as_ref()) {
                    answers.insert(relay_url.clone(), Ok(()));
                }
            }
            RelayMessage::Closed {
                subscription_id,
                message,
            } => {
                log::warn!("{relay_url} closed {subscription_id}: {message}");
                if let Some(answers) = self.unanswered.get_mut(subscription_id.as_ref()) {
                    // One that had sent everything before it closed did not refuse.
                    answers
                        .entry(relay_url.clone())
                        .or_insert_with(|| Err(message.to_string()));
                }
            }
            _ => {}
        }
    }

    /// The subscriptions that, by now, every connected relay has answered. Each is
    /// returned once, with the reasons if all it got was refusals.
    fn take_answered(&mut self, links: &Links) -> Vec<(SubscriptionId, Result<(), String>)> {
        self.unanswered
            .extract_if(|_, answers| {
                !answers.is_empty()
                    && links
                        .0
                        .iter()
                        .all(|(url, link)| *link != Link::Connected || answers.contains_key(url))
            })
            .map(|(id, answers)| {
                let refusals: HashMap<_, _> = answers
                    .iter()
                    .filter_map(|(url, answer)| Some((url.clone(), answer.clone().err()?)))
                    .collect();
                let result = if refusals.len() == answers.len() {
                    Err(NostrEvents::summarise_failures(&refusals))
                } else {
                    Ok(())
                };
                (id, result)
            })
            .collect()
    }

    /// Subscribe to what a relay that has just been reached is missing.
    async fn complete(&self, relay: &Relay) {
        let held = relay.subscriptions().await;
        for (id, filter) in &self.wanted {
            if held.contains_key(id) {
                continue;
            }
            if let Err(e) = relay.subscribe(filter.clone()).with_id(id.clone()).await {
                log::warn!("Failed to subscribe on {}: {e}", relay.url());
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct NostrEvents {
    client: Arc<Client>,
    pubkey: PublicKey,
    keys: Option<Keys>,
    /// Cached contact list (following) fetched during initialization
    /// Shared across all instances via `Arc<RwLock<>>`
    contact_list: Arc<RwLock<Option<Vec<PublicKey>>>>,
}

impl NostrEvents {
    /// Create a new NostrEvents subscription from an `Arc<Client>`.
    ///
    /// The same Arc should be reused across subscriptions to maintain subscription identity.
    /// This ensures that the subscription ID remains constant and the subscription is not
    /// recreated every frame.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    /// use nostr_sdk::prelude::Client;
    /// use nostui::infrastructure::subscription::nostr::NostrEvents;
    ///
    /// let client = Arc::new(Client::default());
    /// let keys = nostr_sdk::prelude::Keys::generate();
    /// let nostr_events = NostrEvents::new(Arc::clone(&client), keys.public_key(), Some(keys));
    /// ```
    #[must_use]
    pub fn new(client: Arc<Client>, pubkey: PublicKey, keys: Option<Keys>) -> Self {
        Self {
            client,
            pubkey,
            keys,
            contact_list: Arc::new(RwLock::new(None)),
        }
    }

    /// Subscribe to the home feed of these accounts and the user's own.
    async fn start_home_feed(
        subscriptions: &mut Subscriptions,
        pubkey: PublicKey,
        followings: Vec<PublicKey>,
        contact_list_cache: &RwLock<Option<Vec<PublicKey>>>,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        // Always include the user's own posts in the home feed,
        // even if they don't follow themselves.
        let authors = with_own_pubkey(followings, pubkey);

        // Cached for loading older notes.
        *contact_list_cache.write().await = Some(authors.clone());

        let filters = home_feed_filters(authors, Timestamp::now());
        Self::subscribe(subscriptions, &FeedKind::Home, filters, msg_tx).await;
    }

    /// Subscribe to these for a feed, and tell the application which ones they are.
    async fn subscribe(
        subscriptions: &mut Subscriptions,
        feed: &FeedKind,
        filters: impl IntoIterator<Item = Filter>,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        for filter in filters {
            let subscription_id = subscriptions.add(filter).await;
            let _ = msg_tx.send(Message::SubscriptionCreated {
                feed: feed.clone(),
                subscription_id,
            });
        }
    }

    fn report_answered(
        subscriptions: &mut Subscriptions,
        links: &Links,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        for (subscription_id, result) in subscriptions.take_answered(links) {
            let _ = msg_tx.send(Message::SubscriptionAnswered {
                subscription_id,
                result,
            });
        }
    }

    /// Look at every relay, subscribe to what the connected ones are missing, and report
    /// how many there are.
    async fn survey(
        client: &Client,
        links: &mut Links,
        subscriptions: &Subscriptions,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        let relays = client.relays().await;
        links.0.retain(|url, _| relays.contains_key(url));
        for (url, relay) in relays {
            let status = relay.status();
            links.observe(url, status);
            if status.is_connected() {
                subscriptions.complete(&relay).await;
            }
        }
        let _ = msg_tx.send(Message::ConnectionsChanged(links.count()));
    }

    /// Decide whether a completed `send_event` actually reached a relay.
    ///
    /// `Ok` from nostr-sdk does not mean the event was accepted: the pool returns
    /// `Ok(output)` once it has tried every relay, recording per-relay rejections and
    /// ack timeouts in `output.failed` and reserving `Err` for setup problems. An event
    /// every relay refused therefore arrives as `Ok` with an empty `success` set, and
    /// reporting that as published would be the very claim this is here to stop.
    ///
    /// One relay accepting is enough — the event exists on the network — so a partial
    /// failure is logged rather than reported.
    ///
    /// "Confirmed", not "accepted", in what it reports. `failed` collects ack timeouts
    /// and dropped sockets alongside outright `OK false` rejections, and those are not
    /// the same thing: a relay can store the event and answer too late to be heard. The
    /// user would then be told it was refused for a note that is on the relay, and would
    /// write it again. Saying only that nothing confirmed it is what is actually known.
    ///
    /// "Accepting" means an `OK true`, checked rather than assumed. `success` also holds
    /// `EventSendStatus::Sent` — written to a socket, never acknowledged — under any
    /// policy but `AckPolicy::all`, so counting the set's size would make this correct
    /// only for as long as nobody changes the policy at the send. Checking the status
    /// makes a change there report failure loudly instead of reinstating the claim this
    /// exists to remove.
    fn relay_verdict(output: &SendEventOutput) -> Result<(), String> {
        if output.success.values().any(EventSendStatus::is_ack) {
            if !output.failed.is_empty() {
                log::warn!(
                    "Event {} accepted by {} relay(s), refused by {}",
                    output.value,
                    output
                        .success
                        .values()
                        .filter(|status| status.is_ack())
                        .count(),
                    Self::describe_failures(&output.failed)
                );
            }
            return Ok(());
        }

        // Everything to the log, a summary to the caller: this string ends up on one
        // line of the status bar, and losing reasons from the log too would leave the
        // failure undiagnosable anywhere.
        if output.failed.is_empty() {
            log::error!(
                "No relay confirmed event {}, and none reported why",
                output.value
            );
        } else {
            log::error!(
                "No relay confirmed event {}: {}",
                output.value,
                Self::describe_failures(&output.failed)
            );
        }

        Err(if output.failed.is_empty() {
            String::from("no relay confirmed the event")
        } else {
            format!(
                "no relay confirmed the event: {}",
                Self::summarise_failures(&output.failed)
            )
        })
    }

    /// How many relays' reasons a *reported* failure names before summarising the rest.
    ///
    /// The status bar is one non-wrapping line and the published content follows this
    /// string, so naming every relay would push the content off the end. The log is not
    /// so constrained, and is the only place the reasons can be read at leisure — so it
    /// gets all of them.
    const REPORTED_FAILURES: usize = 2;

    /// Per-relay failures as `url: reason`, in a stable order so the same outcome always
    /// reads the same way — `failed` is a `HashMap`.
    ///
    /// The one place this rendering exists. The log line and the status line describe the
    /// same failure and must not be able to describe it differently, so the short form
    /// below shortens this rather than rebuilding it.
    fn sorted_failures(failed: &HashMap<RelayUrl, String>) -> Vec<String> {
        let mut reasons: Vec<String> = failed
            .iter()
            .map(|(url, reason)| format!("{url}: {reason}"))
            .collect();
        reasons.sort();
        reasons
    }

    /// Every reason, for the log.
    fn describe_failures(failed: &HashMap<RelayUrl, String>) -> String {
        Self::sorted_failures(failed).join(", ")
    }

    /// The same list, shortened for a status bar that can show one line of it.
    fn summarise_failures(failed: &HashMap<RelayUrl, String>) -> String {
        let mut reasons = Self::sorted_failures(failed);

        let hidden = reasons.len().saturating_sub(Self::REPORTED_FAILURES);
        reasons.truncate(Self::REPORTED_FAILURES);

        if hidden == 0 {
            reasons.join(", ")
        } else {
            format!("{} (and {hidden} more)", reasons.join(", "))
        }
    }

    /// Publish one event and report its outcome to the application.
    ///
    /// This waits for the relays: ten seconds for one that never answers, and ten more if
    /// it asks for authentication. So the main loop runs it beside everything else.
    async fn publish(
        id: Option<PublishId>,
        event_builder: EventBuilder,
        client: &Client,
        keys: Option<&Keys>,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        let result: Result<(), String> = match keys {
            Some(keys) => match event_builder.finalize(keys) {
                // `AckPolicy::all` is nostr-sdk's default, and stating it here
                // rather than inheriting it is what makes `relay_verdict` sound:
                // under any other policy a relay lands in `output.success` as
                // `Sent` — dispatched, not acknowledged — and reporting that as
                // published is the claim this whole change removes.
                Ok(event) => match client.send_event(&event).ack_policy(AckPolicy::all()).await {
                    Ok(output) => Self::relay_verdict(&output),
                    Err(e) => Err(e.to_string()),
                },
                Err(e) => Err(e.to_string()),
            },
            // Unreachable as things stand: the application refuses a publish
            // before queueing it when there is no signing key, and the NIP-38
            // status short-circuits for the same reason. Kept anyway — this is
            // the layer that actually holds the keys, and a future publish path
            // that forgot the check would otherwise sign nothing and say nothing.
            None => Err(String::from("cannot send events in read-only mode")),
        };

        // Reported either way, when anybody is waiting. The application shows a
        // publish as pending until this arrives, so a success that says nothing
        // would leave it pending for good.
        match id {
            Some(id) => {
                let _ = msg_tx.send(Message::EventPublished { id, result });
            }
            // Nobody is waiting on it, but a failure still has to land somewhere:
            // #521 keeps it off the status bar, not out of the log. Read-only
            // mode fails every one of these, and without this there would be no
            // trace of it anywhere.
            None => {
                if let Err(reason) = result {
                    log::error!("Untracked publish failed: {reason}");
                }
            }
        }
    }

    /// Run a single command and report its outcome to the application.
    ///
    /// Awaited by the main loop, which does nothing else meanwhile, so nothing here may
    /// wait for a relay to answer. It is awaited, and not run beside the loop, so that a
    /// `SubscriptionCreated` goes out before the first event of that subscription.
    async fn handle_command(
        cmd: NostrCommand,
        client: &Client,
        subscriptions: &mut Subscriptions,
        pubkey: PublicKey,
        contact_list_cache: Arc<RwLock<Option<Vec<PublicKey>>>>,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        match cmd {
            NostrCommand::SendEventBuilder { .. } => {
                // Handled in the main loop, by `publish`: this is awaited there.
            }
            NostrCommand::AddRelay { url } => {
                if let Err(e) = client.add_relay(&url).await {
                    let _ = msg_tx.send(Message::Error {
                        error: CommandError::AddRelayFailed {
                            url: url.clone(),
                            error: e.to_string(),
                        },
                    });
                } else if let Err(e) = client.connect_relay(&url).await {
                    let _ = msg_tx.send(Message::Error {
                        error: CommandError::ConnectRelayFailed {
                            url,
                            error: e.to_string(),
                        },
                    });
                }
            }
            NostrCommand::RemoveRelay { url } => {
                if let Err(e) = client.remove_relay(&url).await {
                    let _ = msg_tx.send(Message::Error {
                        error: CommandError::RemoveRelayFailed {
                            url,
                            error: e.to_string(),
                        },
                    });
                }
            }
            NostrCommand::LoadMore { feed, since } => {
                // Load more feed events before the specified timestamp.
                // Map the feed to the appropriate domain filter builder; the home
                // feed reuses the contact list cached at init time.
                let filter = match &feed {
                    FeedKind::Home => match contact_list_cache.read().await.clone() {
                        Some(authors) => home_load_more_filter(authors, since),
                        None => {
                            log::warn!("Contact list not cached, cannot load more events");
                            return;
                        }
                    },
                    FeedKind::Mention => mention_load_more_filter(pubkey, since),
                    FeedKind::Author(pubkey) => user_load_more_filter(*pubkey, since),
                };

                Self::subscribe(subscriptions, &feed, [filter], msg_tx).await;
            }
            NostrCommand::Subscribe { feed } => {
                // Both backward (historical) and forward (real-time) events
                let filters = match &feed {
                    FeedKind::Home => {
                        log::warn!("Home feed should be initialized, not subscribed via command");
                        return;
                    }
                    FeedKind::Mention => mention_feed_filters(pubkey, Timestamp::now()),
                    FeedKind::Author(pubkey) => user_feed_filters(*pubkey, Timestamp::now()),
                };
                Self::subscribe(subscriptions, &feed, filters, msg_tx).await;
            }
            NostrCommand::Unsubscribe { subscription_ids } => {
                log::info!(
                    "Unsubscribing from {} subscriptions",
                    subscription_ids.len()
                );
                for id in subscription_ids {
                    subscriptions.remove(&id).await;
                }
            }
            NostrCommand::Shutdown => {
                // Shutdown is handled in the main loop
            }
        }
    }

    /// Main subscription loop that processes notifications and commands
    async fn run_subscription_loop(
        client: Client,
        pubkey: PublicKey,
        keys: Option<Keys>,
        contact_list_cache: Arc<RwLock<Option<Vec<PublicKey>>>>,
        msg_tx: mpsc::UnboundedSender<Message>,
        mut cmd_rx: mpsc::UnboundedReceiver<NostrCommand>,
    ) {
        // Before subscribing to anything, or the first answers would be missed.
        let mut notifications = client.notifications();
        let mut statuses = client.monitor().map(Monitor::subscribe);

        let mut links = Links::default();
        let mut subscriptions = Subscriptions::new(client.clone());
        Self::survey(&client, &mut links, &subscriptions, &msg_tx).await;

        let filter = Filter::new()
            .author(pubkey)
            .kind(Kind::ContactList)
            .limit(1);
        let subscription_id = subscriptions.add(filter).await;
        let mut search = Some(ContactListSearch {
            subscription_id,
            pubkey,
            unanswered: client.relays().await.into_keys().collect(),
            latest: None,
        });
        // When to stop waiting for more answers. `None` once the home feed has started
        // without a list, until one arrives.
        let mut deadline = Some(Instant::now() + CONTACT_LIST_TIMEOUT);
        let mut started = false;

        // Polled by this loop rather than spawned, so they end with it.
        let mut publishes = FuturesUnordered::new();

        let shut_down = loop {
            tokio::select! {
                Some(()) = publishes.next() => {}
                // The search for the contact list is over, or has to go on without one
                () = async {
                    match (&search, deadline) {
                        (Some(search), _) if search.unanswered.is_empty() => {}
                        (Some(_), Some(deadline)) => sleep_until(deadline).await,
                        _ => pending().await,
                    }
                } => {
                    let Some(found) = search.take() else { continue };
                    let followings = found.followings();
                    let missing = followings.is_none() && !found.unanswered.is_empty();

                    if started {
                        let _ = msg_tx.send(Message::HomeFeedRestarted);
                    }
                    Self::start_home_feed(&mut subscriptions, pubkey, followings.unwrap_or_default(), &contact_list_cache, &msg_tx).await;

                    if missing {
                        let _ = msg_tx.send(Message::ContactListMissing);
                        started = true;
                        deadline = None;
                        search = Some(found);
                    } else {
                        subscriptions.remove(&found.subscription_id).await;
                    }
                }
                // A relay was reached or lost
                change = async {
                    match statuses.as_mut() {
                        Some(statuses) => statuses.recv().await,
                        None => pending().await,
                    }
                } => {
                    let before = links.count();
                    match change {
                        Ok(MonitorNotification::StatusChanged { relay_url, status }) => {
                            links.observe(relay_url.clone(), status);
                            if status.is_connected() {
                                if let Ok(Some(relay)) = client.relay(&relay_url).await {
                                    subscriptions.complete(&relay).await;
                                }
                            }
                            let now = links.count();
                            if now != before {
                                log::info!("{relay_url} is {status}: {now:?}");
                                let _ = msg_tx.send(Message::ConnectionsChanged(now));
                            }
                            // Nothing waits for a relay that is gone.
                            Self::report_answered(&mut subscriptions, &links, &msg_tx);
                        }
                        // Some were missed, so what they said is looked up instead
                        Err(RecvError::Lagged(_)) => {
                            Self::survey(&client, &mut links, &subscriptions, &msg_tx).await;
                        }
                        Err(RecvError::Closed) => statuses = None,
                    }
                }
                // Handle incoming notifications from relays
                notification = notifications.next() => {
                    match notification {
                        Some(notif) => {
                            let notif = match search.as_mut() {
                                Some(search) => {
                                    let rest = search.take(notif);
                                    if deadline.is_none() && search.latest.is_some() {
                                        deadline = Some(Instant::now() + LATE_CONTACT_LIST_GRACE);
                                    }
                                    rest
                                }
                                None => Some(notif),
                            };
                            let Some(notif) = notif else { continue };
                            subscriptions.observe(&notif);
                            if msg_tx.send(Message::Notification(Box::new(notif))).is_err() {
                                // Receiver dropped, exit loop
                                break false;
                            }
                            Self::report_answered(&mut subscriptions, &links, &msg_tx);
                        }
                        None => {
                            // Notification channel closed, exit loop
                            break false;
                        }
                    }
                }
                // Handle incoming commands
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(NostrCommand::SendEventBuilder { id, event_builder }) => {
                            publishes.push(Self::publish(id, event_builder, &client, keys.as_ref(), &msg_tx));
                        }
                        Some(NostrCommand::Shutdown) => break true,
                        Some(cmd) => {
                            Self::handle_command(cmd, &client, &mut subscriptions, pubkey, Arc::clone(&contact_list_cache), &msg_tx).await;
                        }
                        None => {
                            // Command channel closed, exit loop
                            break false;
                        }
                    }
                }
            }
        };

        Self::report_unsent(&mut cmd_rx, &msg_tx).await;

        // Before disconnecting, which fails whatever is still waiting for its answer.
        while publishes.next().await.is_some() {}
        if shut_down {
            client.disconnect().await;
        }
    }

    /// Fail every publish still queued when the worker stops.
    ///
    /// Close first, then drain. `cmd_rx` would otherwise stay open until the task
    /// returns, and a publish sent in that window would be accepted by the sender and
    /// dequeued by nobody — leaving the application tracking one that can never be
    /// reported. Drained with `recv` rather than `try_recv` because `send` bumps the
    /// message count before it pushes the value, so `try_recv` reports an empty queue as
    /// `Empty` while a send is mid-flight and would end the loop early; `recv` waits it
    /// out and returns `None` only once the channel is closed and genuinely drained.
    async fn report_unsent(
        cmd_rx: &mut mpsc::UnboundedReceiver<NostrCommand>,
        msg_tx: &mpsc::UnboundedSender<Message>,
    ) {
        cmd_rx.close();

        while let Some(cmd) = cmd_rx.recv().await {
            if let NostrCommand::SendEventBuilder { id: Some(id), .. } = cmd {
                let _ = msg_tx.send(Message::EventPublished {
                    id,
                    result: Err(String::from(
                        "the connection closed before the event was sent",
                    )),
                });
            }
        }
    }
}

impl SubscriptionSource for NostrEvents {
    type Output = Message;
    type Key = u64;

    fn stream(&self) -> BoxStream<'static, Self::Output> {
        let (msg_tx, msg_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        // Clone the Arc, not the Client itself
        let client = Arc::clone(&self.client);
        let pubkey = self.pubkey;
        let keys = self.keys.clone();
        let contact_list_cache = Arc::clone(&self.contact_list);

        tokio::spawn(async move {
            // Send Ready message with command sender
            if msg_tx.send(Message::Ready { sender: cmd_tx }).is_err() {
                // Receiver dropped before ready, exit early
                return;
            }

            // Run the main subscription loop
            // Dereference Arc to get &Client for the function call
            Self::run_subscription_loop(
                (*client).clone(),
                pubkey,
                keys,
                contact_list_cache,
                msg_tx,
                cmd_rx,
            )
            .await;
        });

        stream::unfold(msg_rx, |mut rx| async move {
            let msg = rx.recv().await?;
            Some((msg, rx))
        })
        .boxed()
    }

    fn key(&self) -> Self::Key {
        // Use the Arc pointer address as the structural key
        // Same Arc<Client> instance = same key, different Client instance = different key
        Arc::as_ptr(&self.client) as usize as u64
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use futures::StreamExt;

    fn relay_url(url: &str) -> RelayUrl {
        RelayUrl::parse(url).expect("valid relay url")
    }

    fn send_output(success: &[&str], failed: &[(&str, &str)]) -> SendEventOutput {
        let mut output: SendEventOutput = Output::new(EventId::from_byte_array([0u8; 32]));
        for url in success {
            output.success.insert(relay_url(url), EventSendStatus::Sent);
        }
        for (url, reason) in failed {
            output.failed.insert(relay_url(url), (*reason).to_owned());
        }
        output
    }

    #[test]
    fn a_send_no_relay_confirmed_is_a_failure() {
        // The premise of this whole change: nostr-sdk returns `Ok` once it has tried
        // every relay, so a send nothing confirmed arrives as `Ok` with nothing in
        // `success`. Reporting that as published would put "Posted" on screen for a note
        // no relay is known to hold — which is the bug this exists to remove.
        let output = send_output(&[], &[("wss://a.example", "blocked")]);

        let error = NostrEvents::relay_verdict(&output).expect_err("should be a failure");
        assert!(
            error.contains("no relay confirmed") && error.contains("blocked"),
            "expected the relay's reason to survive, got: {error}"
        );
    }

    #[test]
    fn a_send_no_relay_answered_is_a_failure() {
        assert!(NostrEvents::relay_verdict(&send_output(&[], &[])).is_err());
    }

    #[test]
    fn a_send_nobody_acknowledged_is_not_a_publish() {
        // `Sent` means written to a socket without waiting for an `OK`. It appears under
        // any policy but `AckPolicy::all`, so if that setting is ever dropped from the
        // send this must report failure rather than quietly calling it published.
        //
        // The accepting direction needs a relay to answer `OK true`:
        // `EventSendStatus::Ack` wraps an `EventSendAcknowledgement` with no public
        // constructor, so no `SendEventOutput` assembled here can carry one. It is
        // covered against a local relay in `tests/publish_verdict.rs`.
        let output = send_output(&["wss://a.example"], &[("wss://b.example", "rate-limited")]);

        assert!(NostrEvents::relay_verdict(&output).is_err());
    }

    #[test]
    fn failure_reasons_read_the_same_way_every_time() {
        // `failed` is a `HashMap`, so without sorting the same outcome would render
        // differently from run to run.
        let output = send_output(
            &[],
            &[
                ("wss://b.example", "blocked"),
                ("wss://a.example", "bad sig"),
            ],
        );

        let error = NostrEvents::relay_verdict(&output).expect_err("should be a failure");
        assert!(
            error.find("a.example").expect("a") < error.find("b.example").expect("b"),
            "expected a stable order, got: {error}"
        );
    }

    #[test]
    fn the_short_failure_list_is_a_prefix_of_the_full_one() {
        // The log line and the status line describe the same failure. They may differ in
        // length; they must not differ in what they say about the relays they both name.
        let failed: Vec<(String, String)> = (0..5)
            .map(|i| (format!("wss://relay{i}.example"), format!("reason {i}")))
            .collect();
        let map: HashMap<RelayUrl, String> = failed
            .iter()
            .map(|(url, reason)| (relay_url(url), reason.clone()))
            .collect();

        let full = NostrEvents::describe_failures(&map);
        let short = NostrEvents::summarise_failures(&map);
        let named = short.split(" (and ").next().expect("the named part");

        assert!(
            full.starts_with(named),
            "the short form must name the same relays in the same order\n full:  {full}\n short: {short}"
        );
    }

    #[test]
    fn a_failure_message_does_not_grow_with_the_relay_count() {
        // The status bar is one non-wrapping line and the published content follows this
        // string, so naming every relay would push the content off the end.
        let failed: Vec<(String, String)> = (0..6)
            .map(|i| (format!("wss://relay{i}.example"), format!("reason {i}")))
            .collect();
        let borrowed: Vec<(&str, &str)> = failed
            .iter()
            .map(|(url, reason)| (url.as_str(), reason.as_str()))
            .collect();

        let error = NostrEvents::relay_verdict(&send_output(&[], &borrowed))
            .expect_err("should be a failure");

        assert!(error.contains("(and 4 more)"), "got: {error}");
        assert!(!error.contains("relay5.example"), "got: {error}");
    }

    #[tokio::test]
    async fn a_queued_publish_is_failed_when_the_worker_stops() {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (msg_tx, mut msg_rx) = mpsc::unbounded_channel();

        for cmd in [
            NostrCommand::SendEventBuilder {
                id: Some(PublishId(7)),
                event_builder: EventBuilder::new(Kind::TextNote, "hi"),
            },
            // Nobody waiting on this one, and this one is not a publish at all.
            NostrCommand::SendEventBuilder {
                id: None,
                event_builder: EventBuilder::new(Kind::TextNote, "background"),
            },
            NostrCommand::Subscribe {
                feed: FeedKind::Home,
            },
        ] {
            cmd_tx.send(cmd).expect("the receiver is alive");
        }

        NostrEvents::report_unsent(&mut cmd_rx, &msg_tx).await;

        // The tracked one is reported, so the application does not leave it on "Sending".
        let Some(Message::EventPublished { id, result }) = msg_rx.recv().await else {
            panic!("the queued publish should have been reported");
        };
        assert_eq!(id, PublishId(7));
        assert!(result.is_err());

        // Nothing else is: no one is waiting on the other two.
        assert!(msg_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn draining_shuts_the_channel_so_nothing_is_accepted_and_lost() {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (msg_tx, _msg_rx) = mpsc::unbounded_channel();

        NostrEvents::report_unsent(&mut cmd_rx, &msg_tx).await;

        // A send after this point must fail rather than land in a channel no one reads —
        // that is what `close` before the drain buys, and what tells the application to
        // settle the publish itself.
        assert!(cmd_tx.send(NostrCommand::Shutdown).is_err());
    }

    fn contact_list(author: &Keys, following: &Keys, created_at: u64) -> Event {
        EventBuilder::new(Kind::ContactList, "")
            .tags([Tag::public_key(following.public_key())])
            .custom_created_at(Timestamp::from(created_at))
            .finalize(author)
            .expect("valid contact list event")
    }

    fn search(author: &Keys) -> ContactListSearch {
        ContactListSearch {
            subscription_id: SubscriptionId::new("contacts"),
            pubkey: author.public_key(),
            unanswered: HashSet::from([relay_url("wss://a.example"), relay_url("wss://b.example")]),
            latest: None,
        }
    }

    fn message(from: &str, message: RelayMessage<'static>) -> ClientNotification {
        ClientNotification::Message {
            relay_url: relay_url(from),
            message: Box::new(message),
        }
    }

    #[test]
    fn followings_use_only_the_latest_contact_list() {
        let author = Keys::generate();
        let (unfollowed, following) = (Keys::generate(), Keys::generate());
        let old = contact_list(&author, &unfollowed, 1);
        let latest = contact_list(&author, &following, 2);
        // Newer than both, and somebody else's.
        let foreign = contact_list(&unfollowed, &unfollowed, 3);

        for order in [[&old, &latest, &foreign], [&foreign, &latest, &old]] {
            let mut search = search(&author);
            assert_eq!(search.followings(), None);
            for event in order {
                let event = message(
                    "wss://a.example",
                    RelayMessage::event(search.subscription_id.clone(), event.clone()),
                );
                assert_eq!(search.take(event), None);
            }

            assert_eq!(search.followings(), Some(vec![following.public_key()]));
        }
    }

    #[test]
    fn a_relay_has_answered_the_search_when_it_ends_that_subscription_and_no_other() {
        let mut search = search(&Keys::generate());
        let id = search.subscription_id.clone();
        let other = message(
            "wss://b.example",
            RelayMessage::eose(SubscriptionId::new("other")),
        );

        assert_eq!(search.take(other.clone()), Some(other));
        assert_eq!(
            search.take(message("wss://a.example", RelayMessage::eose(id.clone()))),
            None
        );
        assert_eq!(
            search.unanswered,
            HashSet::from([relay_url("wss://b.example")])
        );
        assert_eq!(
            search.take(message("wss://b.example", RelayMessage::closed(id, "no"))),
            None
        );
        assert_eq!(search.unanswered, HashSet::new());
    }

    #[test]
    fn a_relay_being_tried_again_is_still_down() {
        let url = || relay_url("wss://relay.example.com");
        let down = Connections {
            down: 1,
            ..Connections::default()
        };
        let connected = Connections {
            connected: 1,
            ..Connections::default()
        };
        let connecting = Connections {
            connecting: 1,
            ..Connections::default()
        };
        let mut links = Links::default();

        for (status, expected) in [
            (RelayStatus::Pending, connecting),
            (RelayStatus::Connecting, connecting),
            (RelayStatus::Disconnected, down),
            (RelayStatus::Connecting, down),
            (RelayStatus::Connected, connected),
            (RelayStatus::Disconnected, down),
            (RelayStatus::Connecting, down),
        ] {
            links.observe(url(), status);
            assert_eq!(links.count(), expected, "after {status}");
        }
    }

    #[tokio::test]
    async fn a_subscription_is_answered_once_no_connected_relay_is_left_to() {
        let (fast, slow) = ("wss://fast.example.com", "wss://slow.example.com");
        let mut links = Links::default();
        for url in [fast, slow] {
            links.observe(relay_url(url), RelayStatus::Connected);
        }
        links.observe(
            relay_url("wss://gone.example.com"),
            RelayStatus::Disconnected,
        );
        let mut subscriptions = Subscriptions::new(Client::default());
        let id = subscriptions.add(Filter::new()).await;
        let eose = |from| {
            message(
                from,
                RelayMessage::EndOfStoredEvents(Cow::Owned(id.clone())),
            )
        };

        assert_eq!(subscriptions.take_answered(&links), []);
        subscriptions.observe(&eose(fast));
        assert_eq!(subscriptions.take_answered(&links), []);

        // By its answer, or by going away.
        let mut without_slow = Links(links.0.clone());
        without_slow.observe(relay_url(slow), RelayStatus::Disconnected);
        for (answer, links) in [(Some(eose(slow)), links), (None, without_slow)] {
            let mut subscriptions = Subscriptions {
                client: Client::default(),
                wanted: HashMap::new(),
                unanswered: subscriptions.unanswered.clone(),
            };
            if let Some(answer) = answer {
                subscriptions.observe(&answer);
            }

            assert_eq!(subscriptions.take_answered(&links), [(id.clone(), Ok(()))]);
            assert_eq!(subscriptions.take_answered(&links), [], "only once");
        }
    }

    /// One relay refusing is no news while another has answered.
    #[tokio::test]
    async fn a_subscription_has_failed_only_if_every_relay_refused_it() {
        let (a, b) = ("wss://a.example.com", "wss://b.example.com");
        let mut links = Links::default();
        for url in [a, b] {
            links.observe(relay_url(url), RelayStatus::Connected);
        }
        let mut subscriptions = Subscriptions::new(Client::default());
        for (from_b, expected) in [
            (true, Ok(())),
            (
                false,
                Err(String::from(
                    "wss://a.example.com: blocked: no, wss://b.example.com: blocked: no",
                )),
            ),
        ] {
            let id = subscriptions.add(Filter::new()).await;
            let eose = RelayMessage::EndOfStoredEvents(Cow::Owned(id.clone()));
            let closed = RelayMessage::Closed {
                subscription_id: Cow::Owned(id.clone()),
                message: Cow::Borrowed("blocked: no"),
            };
            if from_b {
                subscriptions.observe(&message(b, eose));
            }
            subscriptions.observe(&message(b, closed.clone()));
            subscriptions.observe(&message(a, closed));

            assert_eq!(subscriptions.take_answered(&links), [(id, expected)]);
        }
    }

    #[tokio::test]
    async fn first_message_is_ready() {
        let client = Arc::new(Client::default());
        let nostr_events = NostrEvents::new(client, Keys::generate().public_key(), None);

        let mut stream = nostr_events.stream();

        // The subscription emits a Ready message (carrying the command sender)
        // before anything else.
        let first = stream
            .next()
            .await
            .expect("subscription should emit a first message");
        assert!(matches!(first, Message::Ready { .. }));
    }

    #[test]
    fn subscription_key_uses_arc_pointer() {
        use tears::SubscriptionSource;

        let client = Arc::new(Client::default());
        let nostr_events1 =
            NostrEvents::new(Arc::clone(&client), Keys::generate().public_key(), None);
        let nostr_events2 = nostr_events1.clone();

        // Same Arc<Client> should produce same key
        assert_eq!(
            nostr_events1.key(),
            nostr_events2.key(),
            "Cloned NostrEvents should share the same Arc and produce the same key"
        );

        // Verify key is not zero (regression test for the bug where ID was always 0)
        let key1 = nostr_events1.key();
        let ptr1 = Arc::as_ptr(&nostr_events1.client) as usize as u64;
        assert_eq!(ptr1, key1, "Key should be based on Arc pointer address");
        assert_ne!(
            ptr1, 0,
            "Arc pointer address should not be zero in normal circumstances"
        );

        // Reusing the same Arc should produce the same key
        let nostr_events3 =
            NostrEvents::new(Arc::clone(&client), Keys::generate().public_key(), None);
        assert_eq!(
            nostr_events1.key(),
            nostr_events3.key(),
            "Different NostrEvents instances with the same Arc<Client> should have the same key"
        );
    }

    #[test]
    fn subscription_key_different_clients() {
        use tears::SubscriptionSource;

        // Create two separate clients with different Arcs
        let client1 = Arc::new(Client::default());
        let client2 = Arc::new(Client::default());

        let nostr_events1 =
            NostrEvents::new(Arc::clone(&client1), Keys::generate().public_key(), None);
        let nostr_events2 =
            NostrEvents::new(Arc::clone(&client2), Keys::generate().public_key(), None);

        // Different Arc<Client> instances should produce different keys
        assert_ne!(
            nostr_events1.key(),
            nostr_events2.key(),
            "Different Arc<Client> instances should produce different subscription keys"
        );

        // Verify both keys use actual pointer addresses
        let ptr1 = Arc::as_ptr(&nostr_events1.client) as usize as u64;
        let ptr2 = Arc::as_ptr(&nostr_events2.client) as usize as u64;
        assert_ne!(
            ptr1, ptr2,
            "Different Arc instances should have different pointer addresses"
        );
    }

    #[test]
    fn subscription_key_different_arc_instances() {
        use tears::SubscriptionSource;

        let client = Client::default();

        // Creating separate Arc instances produces different keys
        let nostr_events1 = NostrEvents::new(
            Arc::new(client.clone()),
            Keys::generate().public_key(),
            None,
        );
        let nostr_events2 = NostrEvents::new(Arc::new(client), Keys::generate().public_key(), None);

        // Different Arc instances should produce different keys
        assert_ne!(
            nostr_events1.key(),
            nostr_events2.key(),
            "Different Arc instances produce different subscription keys"
        );

        // This demonstrates why you must share the same Arc<Client>
        // when you need consistent subscription identity across frames
    }
}
