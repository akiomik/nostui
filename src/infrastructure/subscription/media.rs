use std::future::{self, Future};
use std::time::Duration;

use futures::stream::{self, BoxStream, StreamExt};
use nowhear::{MediaEvent, MediaSource, MediaSourceBuilder, MediaSourceError};
use tears::SubscriptionSource;
use tokio::time::{self, Instant};

/// How long to wait before each retry. A source that fails once more after the last of
/// them is given up on.
const RETRY_DELAYS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];

/// A source that ran at least this long was working, so the failure that ends it starts
/// the delays over rather than using up what an earlier one left.
///
/// Measured in time rather than in events received: a paused player sends none, and a
/// source that sends one and dies, over and over, is not working. Longer than the
/// longest delay, so starting over never makes the retries more frequent than that.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);

/// What the media players on this machine are doing.
///
/// The stream looks after its own source. One that cannot be opened, or that ends, is
/// opened again after a growing delay, and given up on after [`RETRY_DELAYS`]. The only
/// `Err` it yields says that it has given up and why; the failures before that are
/// logged.
///
/// It never ends, and that is what bounds the retries. tears restarts a declared
/// subscription that has ended at the next message from anywhere, so a stream that ended
/// on its last error would be restarted by that very error, with every delay forgotten
/// (#529).
///
/// It can only act on a source that says it failed. On Linux, nowhear 0.5 stays silent
/// when the session bus goes away after the source has started, which looks the same as
/// a paused player, so "now playing" then stops until nostui is restarted.
#[derive(Clone, Debug, Default)]
pub struct MediaEvents;

impl MediaEvents {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl SubscriptionSource for MediaEvents {
    type Output = Result<MediaEvent, MediaSourceError>;
    type Key = ();

    fn stream(&self) -> BoxStream<'static, Self::Output> {
        supervise(|| async {
            let source = MediaSourceBuilder::new().build().await?;
            source.event_stream().await
        })
    }

    fn key(&self) -> Self::Key {}
}

enum Supervised {
    /// About to open the source, with this many retries used.
    Opening {
        retries: usize,
    },
    Running {
        events: BoxStream<'static, MediaEvent>,
        since: Instant,
        retries: usize,
    },
    GaveUp,
}

/// Keep the source that `open` returns running, as [`MediaEvents`] describes.
fn supervise<F, Fut>(open: F) -> BoxStream<'static, Result<MediaEvent, MediaSourceError>>
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<BoxStream<'static, MediaEvent>, MediaSourceError>> + Send,
{
    stream::unfold(
        (open, Supervised::Opening { retries: 0 }),
        |(open, mut state)| async move {
            loop {
                let (error, retries) = match state {
                    Supervised::Opening { retries } => match open().await {
                        Ok(events) => {
                            state = Supervised::Running {
                                events,
                                since: Instant::now(),
                                retries,
                            };
                            continue;
                        }
                        Err(e) => (e, retries),
                    },
                    Supervised::Running {
                        mut events,
                        since,
                        retries,
                    } => {
                        if let Some(event) = events.next().await {
                            let state = Supervised::Running {
                                events,
                                since,
                                retries,
                            };
                            return Some((Ok(event), (open, state)));
                        }

                        // nowhear drops the reason along with the task that had it.
                        let error =
                            MediaSourceError::ConnectionError("the event stream ended".to_owned());
                        let was_working = since.elapsed() >= HEALTHY_AFTER;
                        (error, if was_working { 0 } else { retries })
                    }
                    Supervised::GaveUp => future::pending().await,
                };

                // Waiting does not add support for the platform.
                let delay = match error {
                    MediaSourceError::UnsupportedPlatform => None,
                    _ => RETRY_DELAYS.get(retries),
                };
                let Some(delay) = delay else {
                    return Some((Err(error), (open, Supervised::GaveUp)));
                };

                log::warn!("media source failed, retrying in {delay:?}: {error}");
                time::sleep(*delay).await;
                state = Supervised::Opening {
                    retries: retries + 1,
                };
            }
        },
    )
    .boxed()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use pretty_assertions::assert_eq;
    use tokio::time::timeout;

    use super::*;

    type Opened = Result<BoxStream<'static, MediaEvent>, MediaSourceError>;
    type Supervision = BoxStream<'static, Result<MediaEvent, MediaSourceError>>;

    /// Longer than every delay together, so a stream silent for this long has stopped
    /// trying rather than being between two attempts.
    const LONG_AFTER: Duration = Duration::from_secs(60 * 60);

    fn player_added() -> MediaEvent {
        MediaEvent::PlayerAdded {
            player_name: "Player".to_owned(),
        }
    }

    fn unavailable() -> MediaSourceError {
        MediaSourceError::ConnectionError("no session bus".to_owned())
    }

    fn ended() -> MediaSourceError {
        MediaSourceError::ConnectionError("the event stream ended".to_owned())
    }

    /// Supervise `open`, which is told how many times it was called before, and record
    /// the second at which each call was made.
    fn supervise_recorded(
        open: impl Fn(usize) -> Opened + Send + Sync + 'static,
    ) -> (Supervision, Arc<Mutex<Vec<u64>>>) {
        let opened_at = Arc::new(Mutex::new(vec![]));
        let record = Arc::clone(&opened_at);
        let start = Instant::now();

        let stream = supervise(move || {
            let mut record = record.lock().unwrap_or_else(PoisonError::into_inner);
            let result = open(record.len());
            record.push(start.elapsed().as_secs());
            future::ready(result)
        });

        (stream, opened_at)
    }

    fn seconds(opened_at: &Mutex<Vec<u64>>) -> Vec<u64> {
        opened_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_never_opens_is_retried_with_growing_delays_then_given_up_on() {
        let (mut stream, opened_at) = supervise_recorded(|_| Err(unavailable()));

        // One report for the whole run of failures, not one per attempt.
        assert_eq!(stream.next().await, Some(Err(unavailable())));
        assert_eq!(seconds(&opened_at), [0, 1, 3, 7, 15, 31]);

        // And then silence: neither another attempt, nor the end of the stream, which
        // tears would answer by starting all of this again.
        assert!(timeout(LONG_AFTER, stream.next()).await.is_err());
        assert_eq!(seconds(&opened_at).len(), 6);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_keeps_dying_is_given_up_on_even_if_it_sends_events() {
        let (mut stream, opened_at) =
            supervise_recorded(|_| Ok(stream::iter([player_added()]).boxed()));

        for _ in 0..6 {
            assert_eq!(stream.next().await, Some(Ok(player_added())));
        }
        assert_eq!(stream.next().await, Some(Err(ended())));
        assert_eq!(seconds(&opened_at), [0, 1, 3, 7, 15, 31]);
        assert!(timeout(LONG_AFTER, stream.next()).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_dies_is_reopened_without_reporting_an_error() {
        let (mut stream, opened_at) = supervise_recorded(|calls| match calls {
            0 => Ok(stream::empty().boxed()),
            _ => Ok(stream::iter([player_added()])
                .chain(stream::pending())
                .boxed()),
        });

        assert_eq!(stream.next().await, Some(Ok(player_added())));
        assert_eq!(seconds(&opened_at), [0, 1]);
    }

    /// A source that works for an hour between failures would otherwise be given up on
    /// at the sixth one, days into a session.
    #[tokio::test(start_paused = true)]
    async fn a_source_that_had_been_working_gets_every_retry_again() {
        let (mut stream, opened_at) = supervise_recorded(|calls| match calls {
            // Use up three retries, then work for just long enough.
            3 => Ok(stream::once(time::sleep(HEALTHY_AFTER))
                .filter_map(|()| future::ready(None))
                .boxed()),
            _ => Err(unavailable()),
        });

        assert_eq!(stream.next().await, Some(Err(unavailable())));
        assert_eq!(
            seconds(&opened_at),
            [0, 1, 3, 7, 67 + 1, 67 + 3, 67 + 7, 67 + 15, 67 + 31]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_unsupported_platform_is_not_retried() {
        let (mut stream, opened_at) =
            supervise_recorded(|_| Err(MediaSourceError::UnsupportedPlatform));

        assert_eq!(
            stream.next().await,
            Some(Err(MediaSourceError::UnsupportedPlatform))
        );
        assert!(timeout(LONG_AFTER, stream.next()).await.is_err());
        assert_eq!(seconds(&opened_at), [0]);
    }
}
