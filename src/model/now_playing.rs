//! What the media players are playing, as far as they have said.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// A player went on to this track.
    Started { player: String, track: String },
    /// A player was paused or stopped.
    Interrupted { player: String },
    /// A player goes on with the track it had.
    Resumed { player: String },
    /// A player is gone, or plays something that cannot be shown.
    Gone { player: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Player {
    name: String,
    track: String,
    playing: bool,
}

/// The players that have a track, the one that started last at the end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlaying(Vec<Player>);

impl NowPlaying {
    /// The track that started last, of those still playing.
    pub fn track(&self) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|player| player.playing)
            .map(|player| player.track.as_str())
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Started { player, track } => {
                self.take(&player);
                self.0.push(Player {
                    name: player,
                    track,
                    playing: true,
                });
            }
            Message::Interrupted { player } => {
                if let Some(held) = self.0.iter_mut().find(|held| held.name == player) {
                    held.playing = false;
                }
            }
            Message::Resumed { player } => {
                // One that was playing all along has not started again.
                if self
                    .0
                    .iter()
                    .any(|held| held.name == player && !held.playing)
                {
                    if let Some(held) = self.take(&player) {
                        self.0.push(Player {
                            playing: true,
                            ..held
                        });
                    }
                }
            }
            Message::Gone { player } => {
                self.take(&player);
            }
        }
    }

    fn take(&mut self, name: &str) -> Option<Player> {
        let index = self.0.iter().position(|held| held.name == name)?;
        Some(self.0.remove(index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(player: &str, track: &str) -> Message {
        Message::Started {
            player: player.to_owned(),
            track: track.to_owned(),
        }
    }

    fn interrupted(player: &str) -> Message {
        Message::Interrupted {
            player: player.to_owned(),
        }
    }

    fn resumed(player: &str) -> Message {
        Message::Resumed {
            player: player.to_owned(),
        }
    }

    fn gone(player: &str) -> Message {
        Message::Gone {
            player: player.to_owned(),
        }
    }

    #[test]
    fn the_track_is_the_one_that_started_last_and_is_still_playing() {
        for (messages, expected) in [
            (vec![], None),
            (vec![started("a", "1")], Some("1")),
            (vec![started("a", "1"), started("a", "2")], Some("2")),
            (vec![started("a", "1"), interrupted("a")], None),
            (
                vec![started("a", "1"), interrupted("a"), resumed("a")],
                Some("1"),
            ),
            (vec![started("a", "1"), gone("a")], None),
            (vec![started("a", "1"), gone("a"), resumed("a")], None),
            // What another player does is its own affair.
            (vec![started("a", "1"), interrupted("b")], Some("1")),
            (vec![started("a", "1"), gone("b")], Some("1")),
            (vec![started("a", "1"), resumed("b")], Some("1")),
            (vec![started("a", "1"), started("b", "2")], Some("2")),
            (
                vec![started("a", "1"), started("b", "2"), gone("b")],
                Some("1"),
            ),
            (
                vec![started("a", "1"), started("b", "2"), resumed("a")],
                Some("2"),
            ),
            (
                vec![
                    started("a", "1"),
                    interrupted("a"),
                    started("b", "2"),
                    resumed("a"),
                ],
                Some("1"),
            ),
        ] {
            let mut now_playing = NowPlaying::default();
            for message in messages.clone() {
                now_playing.update(message);
            }

            assert_eq!(now_playing.track(), expected, "{messages:?}");
        }
    }
}
