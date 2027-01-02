//! The message line of the status bar.
//!
//! One line, written by whatever has something to say, often seconds after the key that
//! caused it. Whoever writes says what the line is about and how much it matters, and the
//! bar decides whether it is shown: nobody has to look at what is there first.

use crate::{domain::nostr::FeedKind, model::nostr_gateway::PublishId};

/// What a line is about. A later line about the same thing replaces it, whatever the
/// standing of the two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Publish(PublishId),
    /// What a feed is doing: loading, loaded.
    Feed(FeedKind),
    /// Whether it is known whom the user follows.
    ContactList,
    NowPlaying,
    /// Anything else that went wrong.
    Application,
}

/// How much a line matters, least first. One is not written over by a lesser one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Standing {
    /// Something is under way, and another line will say how it ended.
    Progress,
    /// Something happened that nobody asked for just now.
    Notice,
    /// What the user did worked.
    Confirmation,
    /// Something went wrong. Stays until it is dismissed.
    Failure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub source: Source,
    pub standing: Standing,
    pub label: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Written(Line),
    /// What this was about is no longer so, and nothing takes its place.
    Withdrawn(Source),
    /// The user went on to something else. Takes every line but a failure, which they may
    /// not have seen: it can appear under a key that is being held down.
    MovedOn,
    /// The user dismissed the line, or is trying again.
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    line: Line,
    /// The failures this one was written over.
    earlier: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusBar {
    shown: Option<Shown>,
}

impl StatusBar {
    /// The line as it is drawn.
    pub fn message(&self) -> Option<String> {
        let Shown { line, earlier } = self.shown.as_ref()?;
        let text = line.text.replace('\n', " ");

        Some(match (line.standing, earlier) {
            (Standing::Failure, 0) => format!("[ERR: {}] {text}", line.label),
            // In front, since the end of a long line is cut off.
            (Standing::Failure, _) => {
                format!("[ERR: {}] (+{earlier} earlier) {text}", line.label)
            }
            _ => format!("[{}] {text}", line.label),
        })
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Written(line) => self.write(line),
            Message::Withdrawn(source) => {
                self.shown.take_if(|shown| shown.line.source == source);
            }
            Message::MovedOn => {
                self.shown
                    .take_if(|shown| shown.line.standing != Standing::Failure);
            }
            Message::Dismissed => self.shown = None,
        }
    }

    fn write(&mut self, line: Line) {
        let mut earlier = 0;
        if let Some(shown) = &self.shown {
            if shown.line == line {
                return;
            }
            if shown.line.source != line.source && line.standing < shown.line.standing {
                return;
            }
            if shown.line.standing == Standing::Failure && line.standing == Standing::Failure {
                earlier = shown.earlier + 1;
            }
        }
        self.shown = Some(Shown { line, earlier });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: Source = Source::Publish(PublishId(1));
    const OTHER: Source = Source::Publish(PublishId(2));

    fn line(source: Source, standing: Standing, text: &str) -> Message {
        Message::Written(Line {
            source,
            standing,
            label: "Label".to_owned(),
            text: text.to_owned(),
        })
    }

    fn bar_after(messages: impl IntoIterator<Item = Message>) -> Option<String> {
        let mut bar = StatusBar::default();
        for message in messages {
            bar.update(message);
        }
        bar.message()
    }

    #[test]
    fn nothing_is_shown_at_first() {
        assert_eq!(StatusBar::default().message(), None);
    }

    #[test]
    fn a_line_is_drawn_on_one_row_under_its_label() {
        for (standing, expected) in [
            (Standing::Progress, "[Label] one two"),
            (Standing::Notice, "[Label] one two"),
            (Standing::Confirmation, "[Label] one two"),
            (Standing::Failure, "[ERR: Label] one two"),
        ] {
            assert_eq!(
                bar_after([line(MINE, standing, "one\ntwo")]).as_deref(),
                Some(expected),
            );
        }
    }

    /// Every pair of standings, for two lines about different things.
    #[test]
    fn a_line_gives_way_to_one_that_matters_as_much_and_to_no_lesser_one() {
        let all = [
            Standing::Progress,
            Standing::Notice,
            Standing::Confirmation,
            Standing::Failure,
        ];
        for (held_rank, held) in all.into_iter().enumerate() {
            for (new_rank, new) in all.into_iter().enumerate() {
                let shown =
                    bar_after([line(MINE, held, "held"), line(OTHER, new, "new")]).expect("a line");

                assert_eq!(
                    shown.ends_with("new"),
                    new_rank >= held_rank,
                    "{new:?} over {held:?}: {shown}"
                );
            }
        }
    }

    #[test]
    fn a_line_gives_way_to_any_later_one_about_the_same_thing() {
        assert_eq!(
            bar_after([
                line(MINE, Standing::Failure, "held"),
                line(MINE, Standing::Progress, "new"),
            ])
            .as_deref(),
            Some("[Label] new")
        );
    }

    #[test]
    fn a_failure_written_over_others_says_how_many() {
        let failures = ["one", "two", "three"]
            .into_iter()
            .zip(1..)
            .map(|(text, id)| line(Source::Publish(PublishId(id)), Standing::Failure, text));

        assert_eq!(
            bar_after(failures).as_deref(),
            Some("[ERR: Label] (+2 earlier) three")
        );
    }

    #[test]
    fn the_same_failure_again_is_not_another_one() {
        let failure = || line(Source::Application, Standing::Failure, "again");

        assert_eq!(
            bar_after([failure(), failure()]).as_deref(),
            Some("[ERR: Label] again")
        );
    }

    #[test]
    fn moving_on_takes_everything_but_a_failure() {
        for (standing, left) in [
            (Standing::Progress, None),
            (Standing::Notice, None),
            (Standing::Confirmation, None),
            (Standing::Failure, Some("[ERR: Label] held")),
        ] {
            assert_eq!(
                bar_after([line(MINE, standing, "held"), Message::MovedOn]).as_deref(),
                left,
            );
        }
    }

    #[test]
    fn dismissing_takes_a_failure_and_the_count_of_earlier_ones() {
        assert_eq!(
            bar_after([
                line(MINE, Standing::Failure, "one"),
                line(OTHER, Standing::Failure, "two"),
                Message::Dismissed,
                line(MINE, Standing::Failure, "three"),
            ])
            .as_deref(),
            Some("[ERR: Label] three")
        );
    }

    #[test]
    fn only_the_source_of_a_line_withdraws_it() {
        let held = || line(MINE, Standing::Notice, "held");

        assert_eq!(bar_after([held(), Message::Withdrawn(MINE)]), None);
        assert_eq!(
            bar_after([held(), Message::Withdrawn(OTHER)]).as_deref(),
            Some("[Label] held")
        );
    }
}
