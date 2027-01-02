//! What the worker does when a relay goes away and comes back.
//!
//! `tests/terminal.rs` has what somebody sees of it. These need a relay that has already
//! failed to answer more than once, since nostr-sdk treats the first failure differently,
//! and with the delays nostui runs with that takes half a minute.

use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use futures::stream::BoxStream;
use futures::StreamExt;
use nostr_sdk::prelude::*;
use nostui::domain::nostr::FeedKind;
use nostui::infrastructure::subscription::nostr::NostrEvents;
use nostui::model::nostr_gateway::{Connections, Message, NostrCommand};
use nostui::Result;
use pretty_assertions::assert_eq;
use tears::SubscriptionSource;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};

/// Reached only by a failure.
const DEADLINE: Duration = Duration::from_secs(30);

const ALL_CONNECTED: Connections = Connections {
    connecting: 0,
    connected: 1,
    down: 0,
};

const ALL_DOWN: Connections = Connections {
    connecting: 0,
    connected: 0,
    down: 1,
};

async fn relay_on(port: u16, event: Event) -> Result<LocalRelay> {
    let relay = LocalRelay::builder().port(port).build();
    relay.run().await?;
    relay.add_event(event).await?;

    Ok(relay)
}

fn mention(of: &Keys, content: &str) -> Result<Event> {
    Ok(EventBuilder::new(Kind::TextNote, content)
        .tag(Tag::public_key(of.public_key()))
        .custom_created_at(Timestamp::now() - Duration::from_secs(10))
        .finalize(&Keys::generate())?)
}

/// A worker with one relay, which it tries again at once.
async fn worker(
    url: &RelayUrl,
    me: &Keys,
) -> Result<(
    Client,
    BoxStream<'static, Message>,
    mpsc::UnboundedSender<NostrCommand>,
)> {
    let client = Client::builder().monitor(Monitor::new(64)).build();
    client
        .add_relay(url)
        .retry_interval(Duration::from_millis(50))
        .adjust_retry_interval(false)
        .await?;
    client.connect().await;

    let events = NostrEvents::new(Arc::new(client.clone()), me.public_key(), Some(me.clone()));
    let mut stream = events.stream();
    let Some(Message::Ready { sender }) = stream.next().await else {
        panic!("the subscription's first message is Ready, carrying the command sender");
    };

    Ok((client, stream, sender))
}

/// The next message that `pick` makes something of.
async fn next<T>(
    stream: &mut BoxStream<'static, Message>,
    pick: impl Fn(Message) -> Option<T>,
) -> Result<T> {
    Ok(timeout(DEADLINE, async {
        loop {
            let message = stream.next().await.expect("the worker goes on");
            if let Some(picked) = pick(message) {
                return picked;
            }
        }
    })
    .await?)
}

async fn connections(
    stream: &mut BoxStream<'static, Message>,
    expected: Connections,
) -> Result<()> {
    next(stream, |message| {
        matches!(message, Message::ConnectionsChanged(now) if now == expected).then_some(())
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_asked_for_while_the_relay_was_away_comes_once_it_is_back() -> Result<()> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let me = Keys::generate();
    let relay = relay_on(port, mention(&me, "before")?).await?;
    let url = relay.url().await;
    let (client, mut stream, sender) = worker(&url, &me).await?;
    connections(&mut stream, ALL_CONNECTED).await?;

    let stopping = tokio::spawn(async move {
        // Again and again: a connection hears it only while it waits for a message.
        loop {
            relay.shutdown();
            sleep(Duration::from_millis(10)).await;
        }
    });
    connections(&mut stream, ALL_DOWN).await?;
    stopping.abort();
    let held = client.relay(&url).await?.expect("the relay was added");
    timeout(DEADLINE, async {
        while held.stats().attempts() < 3 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    sender.send(NostrCommand::Subscribe {
        feed: FeedKind::Mention,
    })?;
    let mentions = next(&mut stream, |message| match message {
        Message::SubscriptionCreated {
            feed: FeedKind::Mention,
            subscription_id,
        } => Some(subscription_id),
        _ => None,
    })
    .await?;

    let _relay = relay_on(port, mention(&me, "after")?).await?;
    let content = next(&mut stream, |message| {
        let Message::Notification(notification) = message else {
            return None;
        };
        let ClientNotification::Message { message, .. } = *notification else {
            return None;
        };
        match *message {
            RelayMessage::Event {
                subscription_id,
                event,
            } if *subscription_id == mentions => Some(event.content.clone()),
            _ => None,
        }
    })
    .await?;

    assert_eq!(content, "after");

    Ok(())
}
