//! Nostr subscription gateway contract
//!
//! Protocol types exchanged between the application/model and the Nostr
//! subscription adapter (`infrastructure::subscription::nostr`):
//! - `NostrCommand`: commands sent to the subscription worker
//! - `CommandError`: errors that can occur while executing a command
//! - `Message`: messages emitted by the subscription back to the application
//!
//! These types live in `model` (not `domain`) because they reference
//! `FeedKind`, a UI/model concept that the domain layer is intentionally
//! kept free of. The adapter in `infrastructure` depends inward on this
//! contract, inverting what used to be an `application`/`model` -> `infrastructure`
//! dependency.

use nostr_sdk::prelude::*;
use tokio::sync::mpsc;

use crate::domain::nostr::FeedKind;

/// Identifies one submitted event, so its outcome can be matched back to it.
///
/// Correlated rather than matched by order: an outcome that never arrives — a worker
/// that died, a command dropped on the way — then leaves one stale entry behind instead
/// of shifting every later outcome onto the wrong submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublishId(pub u64);

/// Commands that can be sent to the Nostr subscription
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NostrCommand {
    /// Send an event to relays
    SendEventBuilder {
        /// Where to report the outcome, or `None` for a send nobody is waiting on.
        id: Option<PublishId>,
        event_builder: EventBuilder,
    },
    /// Add a new relay
    AddRelay { url: String },
    /// Remove a relay
    RemoveRelay { url: String },
    /// Load more events for a feed, older than the given timestamp
    LoadMore { feed: FeedKind, since: Timestamp },
    /// Subscribe to a feed
    Subscribe { feed: FeedKind },
    /// Unsubscribe from multiple subscriptions
    Unsubscribe {
        subscription_ids: Vec<SubscriptionId>,
    },
    /// Shutdown the subscription and disconnect from all relays
    Shutdown,
}

/// How many of the relays are in which state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Connections {
    /// Being connected to for the first time.
    pub connecting: usize,
    pub connected: usize,
    /// Lost or never reached. One that is being tried again is still counted here.
    pub down: usize,
}

/// Errors that can occur during command execution
#[derive(Debug, Clone)]
pub enum CommandError {
    /// Failed to add relay
    AddRelayFailed { url: String, error: String },
    /// Failed to connect to relay
    ConnectRelayFailed { url: String, error: String },
    /// Failed to remove relay
    RemoveRelayFailed { url: String, error: String },
}

/// Messages emitted by the Nostr subscription
#[derive(Debug, Clone)]
pub enum Message {
    /// Subscription is ready, provides command sender for user to send commands
    Ready {
        sender: mpsc::UnboundedSender<NostrCommand>,
    },
    /// A relay was reached or lost. Also sent once at the start
    ConnectionsChanged(Connections),
    /// A notification from the relay pool
    Notification(Box<ClientNotification>),
    /// An error occurred during command execution
    Error { error: CommandError },
    /// The outcome of one `SendEventBuilder`, reported whether it succeeded or not.
    ///
    /// Sent exactly once per submitted event. A publish the application never hears
    /// about stays pending; it cannot be mistaken for another one's answer.
    EventPublished {
        id: PublishId,
        result: Result<(), String>,
    },
    /// A subscription was created for a specific tab
    SubscriptionCreated {
        feed: FeedKind,
        subscription_id: SubscriptionId,
    },
    /// Every relay that is connected has sent what it had for this subscription, or closed
    /// it. Sent once for each, and not while no relay has answered.
    SubscriptionAnswered {
        subscription_id: SubscriptionId,
        /// Why there is nothing, if every one of them refused.
        result: Result<(), String>,
    },
    /// The home feed is about to be subscribed to anew, now that it is known whom the user
    /// follows: what it holds and its subscriptions so far are to be dropped.
    HomeFeedRestarted,
    /// Not every relay has answered, and none of those that did knows whom the user
    /// follows. The home feed holds only their own notes until a `HomeFeedRestarted`.
    ContactListMissing,
}
