use std::collections::VecDeque;

use crossterm::event::KeyEvent;
use nostr_sdk::prelude::*;
use ratatui::widgets::{Block, Borders};
use tui_textarea::{CursorMove, TextArea};

use crate::domain::{nostr::Profile, text::shorten_npub};

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    ComposingStarted,
    ReplyStarted {
        to: Box<Event>,
        profile: Box<Option<Profile>>,
    },
    /// The composer was closed. The draft stays for the next time it is opened.
    ComposingCanceled,
    /// The draft was handed over to be published, so the composer is done with it.
    DraftSubmitted,
    /// A draft that was handed over could not be published.
    DraftReturned {
        draft: Box<Draft>,
    },
    KeyEventReceived {
        event: KeyEvent,
    },
}

/// The note being replied to, and what the composer calls its author.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReplyTarget {
    event: Event,
    author: String,
}

/// A draft as it was handed over to be published: all it takes to offer it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    content: String,
    reply_to: Option<ReplyTarget>,
    /// Every content this was sent with, and the time each was dated.
    ///
    /// A failure only says that no relay confirmed it, and one may have it all the same.
    /// The same content under the same date is the same event, which a relay keeps once.
    sent: Vec<(String, Timestamp)>,
}

#[derive(Debug, Clone, Default)]
pub struct Editor<'a> {
    reply_to: Option<ReplyTarget>,
    is_active: bool,
    textarea: TextArea<'a>,
    /// [`Draft::sent`] of the draft in the composer. Empty unless it was returned.
    sent: Vec<(String, Timestamp)>,
    /// Drafts that could not be published, in the order they are offered again.
    ///
    /// Apart from the one in the composer, so that a failure never touches what somebody
    /// is writing or has put away.
    returned: VecDeque<Draft>,
}

impl<'a> Editor<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if editor is active
    pub fn is_active(&self) -> bool {
        self.is_active
    }

    /// Returns the event being replied to, if any
    pub fn reply_target(&self) -> Option<&Event> {
        self.reply_to.as_ref().map(|target| &target.event)
    }

    /// What is in the composer as a draft to hand over, and the time to date it.
    ///
    /// That is `now`, unless the same draft was sent before: then it is the time it was first
    /// dated, which makes it the same event.
    pub fn draft_to_send(&self, now: Timestamp) -> (Draft, Timestamp) {
        let content = self.get_content();
        let mut sent = self.sent.clone();
        let date = match sent.iter().find(|(earlier, _)| *earlier == content) {
            Some((_, date)) => *date,
            None => {
                sent.push((content.clone(), now));
                now
            }
        };

        let draft = Draft {
            content,
            reply_to: self.reply_to.clone(),
            sent,
        };
        (draft, date)
    }

    /// Returns the textarea
    pub fn textarea(&self) -> &TextArea<'_> {
        &self.textarea
    }

    /// Get the current content from the TextArea
    pub fn get_content(&self) -> String {
        self.textarea.lines().join("\n")
    }

    /// Clear the TextArea content
    pub fn clear_content(&mut self) {
        // NOTE: We recreate the TextArea instance instead of using select_all() + delete_str()
        // because that approach has a bug in tui-textarea where undo() after deletion
        // restores an invalid cursor position and causes a panic.
        // Additionally, recreating the instance is the only way to clear the undo/redo history.
        //
        // See:
        // * https://github.com/rhysd/tui-textarea/issues/96
        // * https://github.com/rhysd/tui-textarea/issues/121
        let block = self.textarea.block().cloned();
        self.textarea = TextArea::default();
        if let Some(block) = block {
            self.textarea.set_block(block);
        }
    }

    pub fn update(&mut self, message: Message) {
        match message {
            // Neither of these two touches a draft that was closed: it is there again, and
            // goes to whatever the composer was opened for this time. A returned draft is
            // offered only when there is none, and stays what it was sent as. A new note
            // gets any of them, and a reply only one to the same note: text for somebody
            // else has no business there.
            Message::ComposingStarted => {
                self.put_returned_draft_back();
                if self.is_blank() {
                    if let Some(draft) = self.returned.pop_front() {
                        self.open_returned(draft);
                        return;
                    }
                }
                self.open(None);
            }
            Message::ReplyStarted { to, profile } => {
                self.put_returned_draft_back();
                if self.is_blank() {
                    let same_target = self.returned.iter().position(|draft| {
                        draft
                            .reply_to
                            .as_ref()
                            .is_some_and(|target| target.event.id == to.id)
                    });
                    if let Some(draft) = same_target.and_then(|index| self.returned.remove(index)) {
                        self.open_returned(draft);
                        return;
                    }
                }
                let author = profile.map(|profile| profile.name()).unwrap_or_else(|| {
                    let Ok(npub) = to.pubkey.to_bech32();
                    shorten_npub(npub)
                });
                self.open(Some(ReplyTarget { event: *to, author }));
            }
            Message::ComposingCanceled => {
                self.put_returned_draft_back();
                self.is_active = false;
            }
            Message::DraftSubmitted => {
                self.clear_content();
                self.is_active = false;
                self.reply_to = None;
                self.sent.clear();
            }
            Message::DraftReturned { draft } => self.returned.push_back(*draft),
            Message::KeyEventReceived { event } => {
                if self.is_active {
                    self.textarea.input(event);
                }
            }
        }
    }

    fn is_blank(&self) -> bool {
        self.get_content().trim().is_empty()
    }

    /// Open the composer on what is in it.
    fn open(&mut self, reply_to: Option<ReplyTarget>) {
        let retry = !self.sent.is_empty();
        let title = match (&reply_to, retry) {
            (None, false) => String::from("New note"),
            (None, true) => String::from("Retry note"),
            (Some(target), false) => format!("Replying to {}", target.author),
            (Some(target), true) => format!("Retry reply to {}", target.author),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!("{title}: Press ESC to close"));
        self.textarea.set_block(block);
        self.is_active = true;
        self.reply_to = reply_to;
    }

    fn open_returned(&mut self, draft: Draft) {
        self.textarea = TextArea::from(draft.content.split('\n'));
        self.textarea.move_cursor(CursorMove::Bottom);
        self.textarea.move_cursor(CursorMove::End);
        self.sent = draft.sent;
        self.open(draft.reply_to);
    }

    /// Take a returned draft out of the composer, to be the next one offered. One that was
    /// emptied is done with.
    fn put_returned_draft_back(&mut self) {
        if self.sent.is_empty() {
            return;
        }

        if !self.is_blank() {
            self.returned.push_front(Draft {
                content: self.get_content(),
                reply_to: self.reply_to.take(),
                sent: self.sent.clone(),
            });
        }
        self.sent.clear();
        self.reply_to = None;
        self.clear_content();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::nostr::Profile;
    use crossterm::event::{KeyCode, KeyModifiers};
    use nostr_sdk::prelude::{Event, EventBuilder, Keys, Metadata, Timestamp};

    fn create_test_event() -> Event {
        let keys = Keys::generate();
        EventBuilder::new(Kind::TextNote, "test content")
            .finalize(&keys)
            .expect("Failed to create test event")
    }

    fn create_test_profile() -> Profile {
        let pubkey = Keys::generate().public_key();
        let created_at = Timestamp::now();
        let metadata = Metadata::new().display_name("TestUser");
        Profile::new(pubkey, created_at, metadata)
    }

    fn create_key_event(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn new_editor_default_state() {
        let editor = Editor::new();
        assert!(!editor.is_active());
        assert_eq!(editor.reply_target(), None);
        assert_eq!(editor.get_content(), "");
    }

    #[test]
    fn composing_started() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);

        assert!(editor.is_active());
        assert_eq!(editor.reply_target(), None);
        assert_eq!(editor.get_content(), "");
    }

    #[test]
    fn reply_started_with_profile() {
        let mut editor = Editor::new();
        let event = create_test_event();
        let profile = create_test_profile();

        editor.update(Message::ReplyStarted {
            to: Box::new(event.clone()),
            profile: Box::new(Some(profile)),
        });

        assert!(editor.is_active());
        assert_eq!(editor.reply_target(), Some(&event));
    }

    #[test]
    fn reply_started_without_profile() {
        let mut editor = Editor::new();
        let event = create_test_event();

        editor.update(Message::ReplyStarted {
            to: Box::new(event.clone()),
            profile: Box::new(None),
        });

        assert!(editor.is_active());
        assert_eq!(editor.reply_target(), Some(&event));
    }

    #[test]
    fn composing_canceled() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);
        assert!(editor.is_active());

        editor.update(Message::ComposingCanceled);
        assert!(!editor.is_active());
    }

    #[test]
    fn composing_started_clears_reply_state() {
        let mut editor = Editor::new();
        let event = create_test_event();

        // Start a reply
        editor.update(Message::ReplyStarted {
            to: Box::new(event.clone()),
            profile: Box::new(None),
        });
        assert_eq!(editor.reply_target(), Some(&event));

        // Start new composition
        editor.update(Message::ComposingStarted);
        assert_eq!(editor.reply_target(), None);
    }

    #[test]
    fn key_event_received_when_active() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);

        let key_event = create_key_event(KeyCode::Char('a'));
        editor.update(Message::KeyEventReceived { event: key_event });

        assert_eq!(editor.get_content(), "a");
    }

    #[test]
    fn key_event_received_when_inactive() {
        let mut editor = Editor::new();
        // Editor is inactive by default

        let key_event = create_key_event(KeyCode::Char('a'));
        editor.update(Message::KeyEventReceived { event: key_event });

        // Content should remain empty since editor is inactive
        assert_eq!(editor.get_content(), "");
    }

    #[test]
    fn multiple_key_events() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);

        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('h')),
        });
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('i')),
        });

        assert_eq!(editor.get_content(), "hi");
    }

    #[test]
    fn clear_content_empties_the_buffer() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);

        // Add some content
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('t')),
        });
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('e')),
        });
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('s')),
        });
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('t')),
        });

        assert_eq!(editor.get_content(), "test");

        // Clear content
        editor.clear_content();
        assert_eq!(editor.get_content(), "");
    }

    /// In every order of a note and a reply, since either can find the other's draft. What
    /// it is a draft of is settled by how the composer was opened last.
    #[test]
    fn a_cancelled_draft_is_there_when_the_composer_opens_again() {
        let event = create_test_event();
        let note = || Message::ComposingStarted;
        let reply = || Message::ReplyStarted {
            to: Box::new(event.clone()),
            profile: Box::new(None),
        };

        for (first, second, target) in [
            (note(), note(), None),
            (note(), reply(), Some(&event)),
            (reply(), note(), None),
            (reply(), reply(), Some(&event)),
        ] {
            let mut editor = Editor::new();
            editor.update(first);
            editor.update(Message::KeyEventReceived {
                event: create_key_event(KeyCode::Char('x')),
            });
            editor.update(Message::ComposingCanceled);

            editor.update(second);

            assert!(editor.is_active());
            assert_eq!(editor.get_content(), "x");
            assert_eq!(editor.reply_target(), target);
        }
    }

    #[test]
    fn a_submitted_draft_is_gone_when_the_composer_opens_again() {
        let mut editor = Editor::new();
        editor.update(Message::ReplyStarted {
            to: Box::new(create_test_event()),
            profile: Box::new(None),
        });
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('x')),
        });

        editor.update(Message::DraftSubmitted);

        assert!(!editor.is_active());
        assert_eq!(editor.reply_target(), None);
        editor.update(Message::ComposingStarted);
        assert_eq!(editor.get_content(), "");
    }

    fn type_text(editor: &mut Editor<'_>, text: &str) {
        for c in text.chars() {
            editor.update(Message::KeyEventReceived {
                event: create_key_event(KeyCode::Char(c)),
            });
        }
    }

    fn reply_to(event: &Event) -> Message {
        Message::ReplyStarted {
            to: Box::new(event.clone()),
            profile: Box::new(None),
        }
    }

    /// Open with `opened_by`, type `text`, submit at `date`, and have it fail.
    fn fail_to_publish(editor: &mut Editor<'_>, opened_by: Message, text: &str, date: u64) {
        editor.update(opened_by);
        type_text(editor, text);
        let (draft, _) = editor.draft_to_send(Timestamp::from(date));
        editor.update(Message::DraftSubmitted);
        editor.update(Message::DraftReturned {
            draft: Box::new(draft),
        });
    }

    #[test]
    fn returned_drafts_are_offered_in_order_each_as_what_it_was() {
        let event = create_test_event();
        let mut editor = Editor::new();
        fail_to_publish(&mut editor, reply_to(&event), "reply", 1);
        // By `r` on another note, since `n` would offer the one above.
        fail_to_publish(&mut editor, reply_to(&create_test_event()), "other", 2);
        assert!(!editor.is_active(), "a failure does not open the composer");

        editor.update(Message::ComposingStarted);
        assert_eq!(editor.get_content(), "reply");
        assert_eq!(editor.reply_target(), Some(&event));
        editor.update(Message::DraftSubmitted);

        editor.update(Message::ComposingStarted);
        assert_eq!(editor.get_content(), "other");
        editor.update(Message::DraftSubmitted);

        editor.update(Message::ComposingStarted);
        assert_eq!(editor.get_content(), "");
        assert_eq!(editor.reply_target(), None);
    }

    #[test]
    fn a_returned_draft_touches_neither_an_open_draft_nor_one_put_away() {
        for put_away in [false, true] {
            let mut editor = Editor::new();
            editor.update(Message::ComposingStarted);
            type_text(&mut editor, "failed");
            let (draft, _) = editor.draft_to_send(Timestamp::from(1));
            editor.update(Message::DraftSubmitted);

            editor.update(Message::ComposingStarted);
            type_text(&mut editor, "mine");
            if put_away {
                editor.update(Message::ComposingCanceled);
            }
            editor.update(Message::DraftReturned {
                draft: Box::new(draft),
            });
            if put_away {
                editor.update(Message::ComposingStarted);
            }

            assert!(editor.is_active());
            assert_eq!(editor.get_content(), "mine");
            editor.update(Message::DraftSubmitted);
            editor.update(Message::ComposingStarted);
            assert_eq!(editor.get_content(), "failed");
        }
    }

    #[test]
    fn a_reply_is_offered_only_a_returned_reply_to_the_same_note() {
        let (event, other) = (create_test_event(), create_test_event());
        let mut editor = Editor::new();
        fail_to_publish(&mut editor, Message::ComposingStarted, "note", 1);
        fail_to_publish(&mut editor, reply_to(&event), "reply", 2);

        editor.update(reply_to(&other));
        assert_eq!(editor.get_content(), "");
        assert_eq!(editor.reply_target(), Some(&other));
        editor.update(Message::ComposingCanceled);

        editor.update(reply_to(&event));
        assert_eq!(editor.get_content(), "reply");
        assert_eq!(editor.reply_target(), Some(&event));
    }

    #[test]
    fn a_returned_draft_that_is_closed_keeps_its_edits_and_its_target() {
        let event = create_test_event();
        let mut editor = Editor::new();
        fail_to_publish(&mut editor, reply_to(&event), "two\nlines", 1);

        editor.update(Message::ComposingStarted);
        type_text(&mut editor, "!");
        editor.update(Message::ComposingCanceled);
        // Opened for something else in between, which must not inherit it.
        editor.update(reply_to(&create_test_event()));
        assert_eq!(editor.get_content(), "");
        editor.update(Message::ComposingCanceled);

        editor.update(Message::ComposingStarted);
        assert_eq!(editor.get_content(), "two\nlines!");
        assert_eq!(editor.reply_target(), Some(&event));
    }

    #[test]
    fn a_returned_draft_that_was_emptied_is_not_offered_again() {
        let mut editor = Editor::new();
        fail_to_publish(&mut editor, reply_to(&create_test_event()), "x", 1);

        editor.update(Message::ComposingStarted);
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Backspace),
        });
        editor.update(Message::ComposingCanceled);

        editor.update(Message::ComposingStarted);
        assert_eq!(editor.get_content(), "");
        assert_eq!(editor.reply_target(), None);
    }

    /// Including by way of another: any of them may be on a relay.
    #[test]
    fn only_content_that_was_sent_before_keeps_its_date() {
        let mut editor = Editor::new();
        fail_to_publish(&mut editor, Message::ComposingStarted, "a", 1);
        fail_to_publish(&mut editor, Message::ComposingStarted, "b", 2);

        editor.update(Message::ComposingStarted);
        let now = Timestamp::from(3);
        assert_eq!(editor.get_content(), "ab");
        assert_eq!(editor.draft_to_send(now).1, Timestamp::from(2));
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Backspace),
        });
        assert_eq!(editor.draft_to_send(now).1, Timestamp::from(1));
        type_text(&mut editor, "c");
        assert_eq!(editor.draft_to_send(now).1, now);

        // Not the next note, even if it says the same.
        editor.update(Message::DraftSubmitted);
        editor.update(Message::ComposingStarted);
        type_text(&mut editor, "ab");
        assert_eq!(editor.draft_to_send(now).1, now);
    }

    #[test]
    fn textarea_holds_what_was_typed() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);
        for code in ['h', 'i'] {
            editor.update(Message::KeyEventReceived {
                event: create_key_event(KeyCode::Char(code)),
            });
        }

        // The composer is rendered from this, and from nothing else, so a `textarea()`
        // handing back a fresh or stale `TextArea` would draw an empty box while the
        // user typed. Asserting a new editor's textarea is blank cannot catch that —
        // every default `TextArea` is blank — and `new_editor_default_state` already
        // covers the empty case through `get_content`.
        assert_eq!(editor.textarea().lines(), ["hi"]);
    }

    #[test]
    fn cancel_preserves_content() {
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);

        // Add some content
        editor.update(Message::KeyEventReceived {
            event: create_key_event(KeyCode::Char('t')),
        });
        assert_eq!(editor.get_content(), "t");

        // Cancel composing
        editor.update(Message::ComposingCanceled);
        assert!(!editor.is_active());

        // Content should still be there
        assert_eq!(editor.get_content(), "t");
    }

    #[test]
    fn reply_target_after_multiple_replies() {
        let mut editor = Editor::new();
        let event1 = create_test_event();
        let event2 = create_test_event();

        // Start first reply
        editor.update(Message::ReplyStarted {
            to: Box::new(event1.clone()),
            profile: Box::new(None),
        });
        assert_eq!(editor.reply_target(), Some(&event1));

        // Start second reply
        editor.update(Message::ReplyStarted {
            to: Box::new(event2.clone()),
            profile: Box::new(None),
        });
        assert_eq!(editor.reply_target(), Some(&event2));
    }

    #[test]
    fn ctrl_u_as_first_key_event_when_active() {
        // NOTE: This is a regression test for a tui-textarea bug that occurred
        // when using select_all() + delete_str() to clear content.
        // Ctrl+U (undo) would panic with "cursor (1, 0) exceeds max lines 1".
        // The bug was fixed by recreating the TextArea instance in clear_content()
        // instead of using select_all() + delete_str().
        // See: https://github.com/rhysd/tui-textarea/issues/121
        let mut editor = Editor::new();
        editor.update(Message::ComposingStarted);

        // Send Ctrl+U as the first key event (this should not panic)
        let key_event = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        editor.update(Message::KeyEventReceived { event: key_event });

        // Content should remain empty and editor should still be active
        assert_eq!(editor.get_content(), "");
        assert!(editor.is_active());
    }
}
