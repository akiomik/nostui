//! Whom the worker takes the home feed to be about, by what the relays say and when.
//!
//! `tests/terminal.rs` has the usual case and the one where the relay comes late. These
//! need relays that disagree, or that have nothing to say, and look at what the
//! application is told.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures::stream::BoxStream;
use futures::StreamExt;
use nostr_sdk::prelude::*;
use nostui::domain::nostr::FeedKind;
use nostui::infrastructure::subscription::nostr::NostrEvents;
use nostui::model::nostr_gateway::{Message, NostrCommand};
use nostui::Result;
use pretty_assertions::assert_eq;
use tears::SubscriptionSource;
use tokio::sync::{mpsc, Semaphore};
use tokio::time::{sleep, timeout};

/// Reached only by a failure.
const DEADLINE: Duration = Duration::from_secs(30);

/// Answers no query until it is let go.
#[derive(Debug)]
struct HoldQueries(Arc<Semaphore>);

impl QueryPolicy for HoldQueries {
    fn admit_query<'a>(
        &'a self,
        _query: &'a mut Filter,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = QueryPolicyResult> + Send + 'a>> {
        Box::pin(async move {
            let _ = self.0.acquire().await;
            QueryPolicyResult::Accept
        })
    }
}

fn note(author: &Keys, content: &str) -> Result<Event> {
    Ok(EventBuilder::new(Kind::TextNote, content)
        .custom_created_at(Timestamp::now() - Duration::from_secs(10))
        .finalize(author)?)
}

fn contact_list(author: &Keys, followed: &Keys, age: u64) -> Result<Event> {
    Ok(EventBuilder::new(Kind::ContactList, "")
        .tag(Tag::public_key(followed.public_key()))
        .custom_created_at(Timestamp::now() - Duration::from_secs(age))
        .finalize(author)?)
}

/// The worker's messages, and the sender it gives out: it stops once that is dropped.
async fn worker(
    relays: &[&LocalRelay],
    me: &Keys,
) -> Result<(
    BoxStream<'static, Message>,
    mpsc::UnboundedSender<NostrCommand>,
)> {
    let client = Client::new();
    for relay in relays {
        client.add_relay(relay.url().await).await?;
    }
    client.connect().await;

    let mut stream = NostrEvents::new(Arc::new(client), me.public_key(), Some(me.clone())).stream();
    let Some(Message::Ready { sender }) = stream.next().await else {
        panic!("the subscription's first message is Ready, carrying the command sender");
    };

    Ok((stream, sender))
}

/// What the application is told up to the first note on a home subscription: each message
/// about the feed by name, and the content of that note.
async fn told_until_a_note(stream: &mut BoxStream<'static, Message>) -> Result<Vec<String>> {
    let mut told = Vec::new();
    let mut home = Vec::new();

    timeout(DEADLINE, async {
        while let Some(message) = stream.next().await {
            match message {
                Message::SubscriptionCreated {
                    feed: FeedKind::Home,
                    subscription_id,
                } => home.push(subscription_id),
                Message::ContactListMissing => told.push("missing".to_owned()),
                Message::HomeFeedRestarted => {
                    told.push("restarted".to_owned());
                    home.clear();
                }
                Message::Notification(notification) => {
                    if let ClientNotification::Message { message, .. } = *notification {
                        if let RelayMessage::Event {
                            subscription_id,
                            event,
                        } = *message
                        {
                            assert!(
                                event.kind != Kind::ContactList,
                                "the search is the worker's own"
                            );
                            if home.contains(&subscription_id) {
                                told.push(event.content.clone());
                                return;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    })
    .await?;

    Ok(told)
}

/// A new account: every relay has said that there is no list, so nothing is missing.
#[tokio::test]
async fn an_account_that_follows_nobody_is_not_told_that_its_list_is_missing() -> Result<()> {
    let me = Keys::generate();
    let relay = LocalRelay::new();
    relay.run().await?;
    relay.add_event(note(&me, "mine")?).await?;

    let (mut stream, _sender) = worker(&[&relay], &me).await?;

    assert_eq!(told_until_a_note(&mut stream).await?, ["mine"]);

    Ok(())
}

/// The relay that answers first has the older list. Takes the ten seconds after which the
/// home feed is started without one.
#[tokio::test]
async fn the_newest_of_the_lists_that_come_late_is_used() -> Result<()> {
    let me = Keys::generate();
    let (before, now) = (Keys::generate(), Keys::generate());
    let mut gates = Vec::new();
    let mut relays = Vec::new();
    for (followed, age) in [(&before, 60), (&now, 30)] {
        let gate = Arc::new(Semaphore::new(0));
        let relay = LocalRelay::builder()
            .query_policy(HoldQueries(Arc::clone(&gate)))
            .build();
        relay.run().await?;
        relay.add_event(contact_list(&me, followed, age)?).await?;
        relay.add_event(note(&before, "followed before")?).await?;
        relay.add_event(note(&now, "followed now")?).await?;
        gates.push(gate);
        relays.push(relay);
    }

    let (mut stream, _sender) = worker(&[&relays[0], &relays[1]], &me).await?;
    timeout(DEADLINE, async {
        while let Some(message) = stream.next().await {
            if matches!(message, Message::ContactListMissing) {
                return;
            }
        }
    })
    .await?;
    gates[0].add_permits(1);
    // Not a wait for anything: how far apart the two come is what this is about, and the
    // worker allows two seconds.
    sleep(Duration::from_millis(300)).await;
    gates[1].add_permits(1);

    assert_eq!(
        told_until_a_note(&mut stream).await?,
        ["restarted", "followed now"]
    );

    Ok(())
}
