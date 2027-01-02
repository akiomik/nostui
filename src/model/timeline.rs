pub mod pagination;
pub mod selection;
pub mod tab;
pub mod text_note;

use std::collections::HashMap;

use nostr_sdk::prelude::*;

use crate::{
    domain::nostr::{find_event_id_from_last_e_tag, FeedKind, SortableEventId},
    model::timeline::{
        tab::{Message as TabMessage, TimelineOutcome, TimelineTab},
        text_note::{Message as TextNoteMessage, TextNote},
    },
};

pub enum Message {
    NoteAddedToTab {
        event: Event,
        feed: FeedKind,
    },
    ReactionAdded {
        event: Event,
    },
    RepostAdded {
        event: Event,
    },
    ZapReceiptAdded {
        event: Event,
    },
    PreviousItemSelected,
    NextItemSelected,
    FirstItemSelected,
    LastItemSelected,
    ItemSelected {
        index: usize,
    },
    ItemSelectionCleared,
    TabAdded {
        feed: FeedKind,
    },
    TabRemoved {
        index: usize,
    },
    /// The notes of a feed are going to be loaded anew.
    FeedRestarted {
        feed: FeedKind,
    },
    /// The relays refused to send the older notes of a feed.
    OlderNotesRefused {
        feed: FeedKind,
    },
    TabSelected {
        index: usize,
    },
    NextTabSelected,
    PreviousTabSelected,
}

#[derive(Debug, Clone)]
pub struct Timeline {
    // Tab management
    tabs: Vec<TimelineTab>,
    active_tab_index: usize,

    // Centralized event storage (shared across all tabs)
    // Each event is stored once here and referenced by EventId from tabs
    notes: HashMap<EventId, TextNote>,
}

impl Timeline {
    /// Forward an engagement event (reaction, repost, zap receipt) to the note
    /// it targets, identified by the last `e` tag.
    fn apply_engagement(&mut self, event: Event, to_message: fn(Event) -> TextNoteMessage) {
        if let Some(target_event_id) = find_event_id_from_last_e_tag(&event) {
            self.notes.entry(target_event_id).and_modify(|note| {
                note.update(to_message(event));
            });
        }
    }

    /// Get all tabs
    pub fn tabs(&self) -> &[TimelineTab] {
        &self.tabs
    }

    /// Get the active tab index
    pub fn active_tab_index(&self) -> usize {
        self.active_tab_index
    }

    /// Get the last tab index
    pub fn last_tab_index(&self) -> usize {
        self.tabs.len().saturating_sub(1)
    }

    /// Get the active tab
    ///
    /// # Panics
    /// Panics if active_tab_index is out of bounds (this indicates a bug in the implementation)
    pub fn active_tab(&self) -> &TimelineTab {
        self.tabs
            .get(self.active_tab_index)
            .expect("BUG: active_tab_index is out of bounds")
    }

    /// Get the active tab mutably
    ///
    /// # Panics
    /// Panics if active_tab_index is out of bounds (this indicates a bug in the implementation)
    fn active_tab_mut(&mut self) -> &mut TimelineTab {
        self.tabs
            .get_mut(self.active_tab_index)
            .expect("BUG: active_tab_index is out of bounds")
    }

    /// Find a tab by its feed
    /// Returns the index of the tab if found, or None if not found
    pub fn find_tab_by_feed(&self, feed: &FeedKind) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.feed() == feed)
    }

    /// Get the length of the active timeline
    pub fn len(&self) -> usize {
        self.active_tab().len()
    }

    /// Check if the active timeline is empty
    ///
    /// This mirrors `len()`, which counts items in the active tab, so that
    /// `len() == 0` is always equivalent to `is_empty()`.
    pub fn is_empty(&self) -> bool {
        self.active_tab().is_empty()
    }

    /// Get the index of currently selected note in the active tab
    pub fn selected_index(&self) -> Option<usize> {
        self.active_tab().selected_index()
    }

    /// Get the currently selected note from the active tab
    pub fn selected_note(&self) -> Option<&TextNote> {
        // Get the SortableEventId from the selected index, then look up in the HashMap
        let index = self.selected_index()?;
        self.note_by_index(index)
    }

    pub fn note_by_index(&self, index: usize) -> Option<&TextNote> {
        let event_id = self.active_tab().event_id_by_index(index)?.id;
        self.notes.get(&event_id)
    }

    /// Check if currently loading more events
    pub fn is_loading_more_for_feed(&self, feed: &FeedKind) -> Option<bool> {
        self.find_tab_by_feed(feed)
            .map(|index| self.tabs[index].is_loading_more())
    }

    /// Get the oldest timestamp in the active timeline (for pagination)
    pub fn oldest_timestamp(&self) -> Option<Timestamp> {
        self.active_tab().oldest_timestamp()
    }

    /// Check if the user has scrolled to the bottom of the active timeline
    pub fn is_at_bottom(&self) -> bool {
        let tab = self.active_tab();
        tab.is_at_bottom()
    }

    #[must_use]
    pub fn update(&mut self, message: Message) -> Option<TimelineOutcome> {
        match message {
            Message::NoteAddedToTab { event, feed } => {
                // Find the tab index for the specified feed
                let tab_index = match self.find_tab_by_feed(&feed) {
                    Some(index) => index,
                    None => {
                        // Tab not found - cannot add note
                        log::warn!("Cannot add note: tab {feed:?} not found");
                        return None;
                    }
                };

                // Store event in centralized storage
                let event_id = event.id;
                let created_at = event.created_at;
                self.notes
                    .entry(event_id)
                    .or_insert_with(|| TextNote::new(event.clone()));

                // Create SortableEventId and insert into tab
                let sortable_id = SortableEventId::new(event_id, created_at);
                let tab = &mut self.tabs[tab_index];

                // Store the insert result
                return tab.update(TabMessage::NoteAdded(sortable_id));
            }
            Message::ReactionAdded { event } => {
                self.apply_engagement(event, TextNoteMessage::ReactionReceived);
            }
            Message::RepostAdded { event } => {
                self.apply_engagement(event, TextNoteMessage::RepostReceived);
            }
            Message::ZapReceiptAdded { event } => {
                self.apply_engagement(event, TextNoteMessage::ZapReceiptReceived);
            }
            Message::PreviousItemSelected => {
                let tab = self.active_tab_mut();
                return tab.update(TabMessage::PreviousItemSelected);
            }
            Message::NextItemSelected => {
                let tab = self.active_tab_mut();
                return tab.update(TabMessage::NextItemSelected);
            }
            Message::FirstItemSelected => {
                let tab = self.active_tab_mut();
                return tab.update(TabMessage::FirstItemSelected);
            }
            Message::LastItemSelected => {
                let tab = self.active_tab_mut();
                return tab.update(TabMessage::LastItemSelected);
            }
            Message::ItemSelected { index } => {
                let tab = self.active_tab_mut();
                return tab.update(TabMessage::ItemSelected(index));
            }
            Message::ItemSelectionCleared => {
                let tab = self.active_tab_mut();
                return tab.update(TabMessage::SelectionCleared);
            }
            Message::TabAdded { feed } => {
                // Check if a tab for the same feed already exists
                if self.find_tab_by_feed(&feed).is_some() {
                    log::warn!("Tab for this feed already exists");
                    return None;
                }

                // Create and add the new tab
                let new_tab = TimelineTab::new(feed);
                self.tabs.push(new_tab);

                // Switch to the new tab
                self.active_tab_index = self.last_tab_index();
            }
            Message::FeedRestarted { feed } => {
                if let Some(index) = self.find_tab_by_feed(&feed) {
                    self.tabs[index] = TimelineTab::new(feed);
                }
            }
            Message::OlderNotesRefused { feed } => {
                let index = self.find_tab_by_feed(&feed)?;
                return self.tabs[index].update(TabMessage::OlderNotesRefused);
            }
            Message::TabRemoved { index } => {
                // Validate index
                if index >= self.tabs.len() {
                    log::warn!("Tab index out of bounds");
                    return None;
                }

                // Cannot remove the Home tab
                if matches!(self.tabs[index].feed(), FeedKind::Home) {
                    log::warn!("Cannot remove the Home tab");
                    return None;
                }

                // Remove the tab
                self.tabs.remove(index);

                // Adjust active_tab_index if necessary
                if self.active_tab_index >= self.tabs.len() {
                    // If we removed the last tab and it was active, move to the previous tab
                    self.active_tab_index = self.last_tab_index();
                } else if index < self.active_tab_index {
                    // If we removed a tab before the active one, adjust the index
                    self.active_tab_index -= 1;
                } else if index == self.active_tab_index {
                    // If we removed the active tab, stay at the same index (which now points to the next tab)
                    // or move to the last tab if we removed the last one
                    if self.active_tab_index >= self.tabs.len() {
                        self.active_tab_index = self.last_tab_index();
                    }
                }
            }
            Message::TabSelected { index } => {
                if index < self.tabs.len() {
                    self.active_tab_index = index;
                }
            }
            Message::NextTabSelected => {
                if self.active_tab_index < self.tabs.len() - 1 {
                    self.active_tab_index += 1;
                }
            }
            Message::PreviousTabSelected => {
                self.active_tab_index = self.active_tab_index.saturating_sub(1);
            }
        }

        None
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            tabs: vec![TimelineTab::new_home()],
            active_tab_index: 0,
            notes: HashMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper function to create test events
    fn create_test_event(timestamp: u64, content: &str) -> Event {
        let keys = Keys::generate();

        // Create a basic text note event. Each event gets a freshly generated author, so
        // the ids are distinct without the caller having to arrange it.
        EventBuilder::new(Kind::TextNote, content)
            .custom_created_at(Timestamp::from(timestamp))
            .finalize(&keys)
            .expect("Failed to create test event")
    }

    // Helper function to create a reaction event
    fn create_reaction_event(target_event: &Event, timestamp: u64) -> Event {
        let keys = Keys::generate();
        EventBuilder::new(Kind::Reaction, "+")
            .tags([
                Tag::event(target_event.id),
                Tag::public_key(target_event.pubkey),
            ])
            .custom_created_at(Timestamp::from(timestamp))
            .finalize(&keys)
            .expect("Failed to create reaction event")
    }

    // Helper function to create a repost event
    fn create_repost_event(target_event: &Event, timestamp: u64) -> Event {
        let keys = Keys::generate();
        EventBuilder::new(Kind::Repost, target_event.as_json())
            .tags([
                Tag::event(target_event.id),
                Tag::public_key(target_event.pubkey),
            ])
            .custom_created_at(Timestamp::from(timestamp))
            .finalize(&keys)
            .expect("Failed to create repost event")
    }

    // Helper function to create a zap receipt event
    fn create_zap_receipt_event(target_event_id: EventId, timestamp: u64) -> Event {
        let keys = Keys::generate();
        EventBuilder::new(Kind::ZapReceipt, "")
            .tags(vec![Tag::event(target_event_id)])
            .custom_created_at(Timestamp::from(timestamp))
            .finalize(&keys)
            .expect("Failed to create zap receipt event")
    }

    #[test]
    fn timeline_default_is_one_empty_tab() {
        let timeline = Timeline::default();

        assert_eq!(timeline.tabs().len(), 1);
        assert_eq!(timeline.active_tab_index(), 0);
        assert_eq!(timeline.last_tab_index(), 0);
        assert_eq!(timeline.len(), 0);
        assert!(timeline.is_empty());
        assert_eq!(timeline.selected_index(), None);
    }

    #[test]
    fn active_tab_starts_as_an_empty_home_tab() {
        let timeline = Timeline::default();
        let active_tab = timeline.active_tab();

        assert_eq!(active_tab.feed(), &FeedKind::Home);
        assert_eq!(active_tab.len(), 0);
    }

    #[test]
    fn find_tab_by_feed_returns_the_index_or_none() {
        let mut timeline = Timeline::default();

        // Home tab should be at index 0
        assert_eq!(timeline.find_tab_by_feed(&FeedKind::Home), Some(0));

        // Non-existent tab should return None
        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        assert_eq!(timeline.find_tab_by_feed(&FeedKind::Author(pubkey)), None);

        // Add a user timeline tab
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        assert_eq!(
            timeline.find_tab_by_feed(&FeedKind::Author(pubkey)),
            Some(1)
        );
    }

    #[test]
    fn note_added_to_home_tab() {
        let mut timeline = Timeline::default();
        let event = create_test_event(1000, "Hello, Nostr!");
        let event_id = event.id;

        let _ = timeline.update(Message::NoteAddedToTab {
            event,
            feed: FeedKind::Home,
        });

        assert_eq!(timeline.len(), 1);
        assert!(!timeline.is_empty());
        assert!(timeline.notes.contains_key(&event_id));
        assert_eq!(timeline.oldest_timestamp(), Some(Timestamp::from(1000)));
    }

    #[test]
    fn note_added_to_nonexistent_tab() {
        let mut timeline = Timeline::default();
        let event = create_test_event(1000, "Hello, Nostr!");

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::NoteAddedToTab {
            event,
            feed: FeedKind::Author(pubkey),
        });

        // Note should not be added
        assert_eq!(timeline.len(), 0);
        assert!(timeline.is_empty());
    }

    #[test]
    fn is_empty_reflects_active_tab() {
        let mut timeline = Timeline::default();
        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");

        // Add a note only to a non-active tab
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });
        let event = create_test_event(1000, "Note");
        let _ = timeline.update(Message::NoteAddedToTab {
            event,
            feed: FeedKind::Author(pubkey),
        });

        // The active tab (Author feed) has the note
        assert_eq!(timeline.len(), 1);
        assert!(!timeline.is_empty());

        // Switching to the empty Home tab keeps len() and is_empty() consistent,
        // even though the centralized storage still holds the note
        let _ = timeline.update(Message::TabSelected { index: 0 });
        assert_eq!(timeline.len(), 0);
        assert!(timeline.is_empty());
    }

    #[test]
    fn note_added_shared_storage() {
        let mut timeline = Timeline::default();

        // Add a user timeline tab
        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Add the same event to both tabs
        let event = create_test_event(1000, "Shared note");
        let event_id = event.id;

        let _ = timeline.update(Message::NoteAddedToTab {
            event: event.clone(),
            feed: FeedKind::Home,
        });

        let _ = timeline.update(Message::NoteAddedToTab {
            event,
            feed: FeedKind::Author(pubkey),
        });

        // Event should be stored only once in centralized storage
        assert_eq!(timeline.notes.len(), 1);
        assert!(timeline.notes.contains_key(&event_id));

        // Both tabs should reference the event
        assert_eq!(timeline.tabs[0].len(), 1);
        assert_eq!(timeline.tabs[1].len(), 1);
    }

    #[test]
    fn multiple_notes_sorting() {
        let mut timeline = Timeline::default();

        // Add notes in non-chronological order
        let event1 = create_test_event(3000, "Newest");
        let event2 = create_test_event(1000, "Oldest");
        let event3 = create_test_event(2000, "Middle");

        let _ = timeline.update(Message::NoteAddedToTab {
            event: event2,
            feed: FeedKind::Home,
        });

        let _ = timeline.update(Message::NoteAddedToTab {
            event: event1,
            feed: FeedKind::Home,
        });

        let _ = timeline.update(Message::NoteAddedToTab {
            event: event3,
            feed: FeedKind::Home,
        });

        assert_eq!(timeline.len(), 3);
        assert_eq!(timeline.oldest_timestamp(), Some(Timestamp::from(1000)));
    }

    #[test]
    fn reaction_added() {
        let mut timeline = Timeline::default();

        // Add a text note first
        let text_event = create_test_event(1000, "Original note");
        let text_event_id = text_event.id;

        let _ = timeline.update(Message::NoteAddedToTab {
            event: text_event.clone(),
            feed: FeedKind::Home,
        });

        // Add a reaction to the text note
        let reaction_event = create_reaction_event(&text_event, 1001);
        let _ = timeline.update(Message::ReactionAdded {
            event: reaction_event,
        });

        // Verify the reaction was added to the note
        let note = timeline
            .notes
            .get(&text_event_id)
            .expect("Note should exist");
        assert_eq!(note.reactions_count(), 1);
    }

    #[test]
    fn reaction_added_to_nonexistent_note() {
        let mut timeline = Timeline::default();

        // Add a reaction to a non-existent note
        let nonexistent_event = create_test_event(999, "Nonexistent");
        let reaction_event = create_reaction_event(&nonexistent_event, 1000);

        let _ = timeline.update(Message::ReactionAdded {
            event: reaction_event,
        });

        // Should not cause any issues
        assert_eq!(timeline.notes.len(), 0);
    }

    #[test]
    fn repost_added() {
        let mut timeline = Timeline::default();

        // Add a text note first
        let text_event = create_test_event(1000, "Original note");
        let text_event_id = text_event.id;

        let _ = timeline.update(Message::NoteAddedToTab {
            event: text_event.clone(),
            feed: FeedKind::Home,
        });

        // Add a repost
        let repost_event = create_repost_event(&text_event, 1001);
        let _ = timeline.update(Message::RepostAdded {
            event: repost_event,
        });

        // Verify the repost was added
        let note = timeline
            .notes
            .get(&text_event_id)
            .expect("Note should exist");
        assert_eq!(note.reposts_count(), 1);
    }

    #[test]
    fn zap_receipt_added() {
        let mut timeline = Timeline::default();

        // Add a text note first
        let text_event = create_test_event(1000, "Original note");
        let text_event_id = text_event.id;

        let _ = timeline.update(Message::NoteAddedToTab {
            event: text_event,
            feed: FeedKind::Home,
        });

        // Add a zap receipt
        let zap_event = create_zap_receipt_event(text_event_id, 1001);
        let _ = timeline.update(Message::ZapReceiptAdded { event: zap_event });

        // Verify the zap receipt was added
        let note = timeline
            .notes
            .get(&text_event_id)
            .expect("Note should exist");
        assert_eq!(note.zap_amount(), 0); // Amount is 0 because we didn't add an amount tag
    }

    #[test]
    fn item_selection() {
        let mut timeline = Timeline::default();

        // Add some notes
        for i in 0..5 {
            let event = create_test_event(1000 + i, &format!("Note {i}"));
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Home,
            });
        }

        // Test selecting an item
        let _ = timeline.update(Message::ItemSelected { index: 2 });
        assert_eq!(timeline.selected_index(), Some(2));

        // Test clearing selection
        let _ = timeline.update(Message::ItemSelectionCleared);
        assert_eq!(timeline.selected_index(), None);
    }

    #[test]
    fn navigation_through_items() {
        let mut timeline = Timeline::default();

        // Add some notes
        for i in 0..5 {
            let event = create_test_event(1000 + i, &format!("Note {i}"));
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Home,
            });
        }

        // Select first item
        let _ = timeline.update(Message::FirstItemSelected);
        assert_eq!(timeline.selected_index(), Some(0));

        // Move to next item
        let _ = timeline.update(Message::NextItemSelected);
        assert_eq!(timeline.selected_index(), Some(1));

        // Move to previous item
        let _ = timeline.update(Message::PreviousItemSelected);
        assert_eq!(timeline.selected_index(), Some(0));

        // Move to last item
        let _ = timeline.update(Message::LastItemSelected);
        assert_eq!(timeline.selected_index(), Some(4));
    }

    #[test]
    fn selected_note_follows_the_selection() {
        let mut timeline = Timeline::default();

        // Two notes, and both ends of the selection checked. With one note at index 0,
        // a `selected_note` that ignored the selection and returned the tab's first
        // note would pass, and the `None` branch would never run.
        // Newest first, as the tab stores them, so this reads in index order.
        let mut ids = Vec::new();
        for timestamp in [2000, 1000] {
            let event = create_test_event(timestamp, "Test note");
            ids.push(event.id);
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Home,
            });
        }

        assert!(
            timeline.selected_note().is_none(),
            "nothing is selected yet"
        );

        for (index, id) in ids.iter().enumerate() {
            let _ = timeline.update(Message::ItemSelected { index });

            let selected = timeline.selected_note().expect("a note is selected");
            assert_eq!(selected.as_event().id, *id, "index {index}");
        }
    }

    #[test]
    fn note_by_index_finds_a_note_and_is_none_out_of_range() {
        let mut timeline = Timeline::default();

        let event = create_test_event(1000, "Test note");
        let event_id = event.id;

        let _ = timeline.update(Message::NoteAddedToTab {
            event,
            feed: FeedKind::Home,
        });

        let note = timeline.note_by_index(0);
        assert!(note.is_some());
        assert_eq!(note.expect("Should have note").as_event().id, event_id);

        let out_of_bounds = timeline.note_by_index(10);
        assert!(out_of_bounds.is_none());
    }

    #[test]
    fn loading_more_started_when_scrolling_to_bottom() {
        let mut timeline = Timeline::default();

        // Add some notes
        for i in 0..3 {
            let event = create_test_event(1000 + i, &format!("Note {i}"));
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Home,
            });
        }

        // Select the last item (bottom)
        let _ = timeline.update(Message::LastItemSelected);
        assert!(timeline.is_at_bottom());

        // Try to scroll down - this should trigger loading more
        let _ = timeline.update(Message::NextItemSelected);

        // Verify loading state
        let is_loading = timeline.is_loading_more_for_feed(&FeedKind::Home);
        assert_eq!(is_loading, Some(true));
    }

    #[test]
    fn loading_more_completes_when_older_event_arrives() {
        let mut timeline = Timeline::default();

        // Add initial note
        let event1 = create_test_event(2000, "Recent note");
        let _ = timeline.update(Message::NoteAddedToTab {
            event: event1,
            feed: FeedKind::Home,
        });

        // Select the last item and scroll down to trigger loading more
        let _ = timeline.update(Message::LastItemSelected);
        let _ = timeline.update(Message::NextItemSelected);
        assert_eq!(
            timeline.is_loading_more_for_feed(&FeedKind::Home),
            Some(true)
        );

        // Add an older note (timestamp < loading_more_since)
        let event2 = create_test_event(1000, "Older note");
        let _ = timeline.update(Message::NoteAddedToTab {
            event: event2,
            feed: FeedKind::Home,
        });

        // Loading should complete automatically
        assert_eq!(
            timeline.is_loading_more_for_feed(&FeedKind::Home),
            Some(false)
        );
    }

    #[test]
    fn is_at_bottom_only_on_the_last_note() {
        let mut timeline = Timeline::default();

        // Empty timeline is not at bottom
        assert!(!timeline.is_at_bottom());

        // Add some notes
        for i in 0..5 {
            let event = create_test_event(1000 + i, &format!("Note {i}"));
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Home,
            });
        }

        // Pins what the loop above is assumed to have produced. `notes` is a set, so
        // events that collided would leave fewer than five, and the loop below would
        // quietly check fewer indices while still passing — the weakening this catches.
        assert_eq!(timeline.len(), 5);

        // Every index but the last, rather than a sample of them: "only" is not earned
        // by checking the first and one in the middle, since `selected_index >= len - 2`
        // would pass that and report the bottom a note early, firing the load-more path
        // before the user reaches it.
        let last = timeline.len() - 1;
        for index in 0..last {
            let _ = timeline.update(Message::ItemSelected { index });
            assert!(!timeline.is_at_bottom(), "index {index} of {last}");
        }

        let _ = timeline.update(Message::ItemSelected { index: last });
        assert!(timeline.is_at_bottom());
    }

    #[test]
    fn tab_added() {
        let mut timeline = Timeline::default();
        assert_eq!(timeline.tabs().len(), 1);

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        assert_eq!(timeline.tabs().len(), 2);
        assert_eq!(timeline.active_tab_index(), 1); // Should switch to new tab
        assert_eq!(timeline.active_tab().feed(), &FeedKind::Author(pubkey));
    }

    #[test]
    fn tab_added_duplicate() {
        let mut timeline = Timeline::default();

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Try to add the same tab again
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Should still have only 2 tabs (Home + Author feed)
        assert_eq!(timeline.tabs().len(), 2);
    }

    #[test]
    fn tab_removed() {
        let mut timeline = Timeline::default();

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        assert_eq!(timeline.tabs().len(), 2);
        assert_eq!(timeline.active_tab_index(), 1);

        // Remove the user timeline tab
        let _ = timeline.update(Message::TabRemoved { index: 1 });

        assert_eq!(timeline.tabs().len(), 1);
        assert_eq!(timeline.active_tab_index(), 0);
    }

    #[test]
    fn tab_removed_cannot_remove_home() {
        let mut timeline = Timeline::default();

        // Try to remove the Home tab
        let _ = timeline.update(Message::TabRemoved { index: 0 });

        // Home tab should still exist
        assert_eq!(timeline.tabs().len(), 1);
        assert_eq!(timeline.active_tab().feed(), &FeedKind::Home);
    }

    #[test]
    fn tab_removed_out_of_bounds() {
        let mut timeline = Timeline::default();

        // Try to remove a non-existent tab
        let _ = timeline.update(Message::TabRemoved { index: 10 });

        // Should have no effect
        assert_eq!(timeline.tabs().len(), 1);
    }

    #[test]
    fn tab_removed_adjusts_active_index() {
        let mut timeline = Timeline::default();

        let pubkey1 = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let pubkey2 = PublicKey::from_slice(&[2u8; 32]).expect("Valid pubkey");

        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey1),
        });
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey2),
        });

        // Now we have: [Home, User1, User2], active = 2
        assert_eq!(timeline.tabs().len(), 3);
        assert_eq!(timeline.active_tab_index(), 2);

        // Remove the middle tab
        let _ = timeline.update(Message::TabRemoved { index: 1 });

        // Now we have: [Home, User2], active should be adjusted to 1
        assert_eq!(timeline.tabs().len(), 2);
        assert_eq!(timeline.active_tab_index(), 1);
    }

    #[test]
    fn tab_removed_active_tab() {
        let mut timeline = Timeline::default();

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Active tab is now the user timeline (index 1)
        assert_eq!(timeline.active_tab_index(), 1);

        // Remove the active tab
        let _ = timeline.update(Message::TabRemoved { index: 1 });

        // Should fall back to index 0 (Home)
        assert_eq!(timeline.tabs().len(), 1);
        assert_eq!(timeline.active_tab_index(), 0);
    }

    #[test]
    fn tab_selected() {
        let mut timeline = Timeline::default();

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Switch to Home tab
        let _ = timeline.update(Message::TabSelected { index: 0 });
        assert_eq!(timeline.active_tab_index(), 0);

        // Switch back to user timeline
        let _ = timeline.update(Message::TabSelected { index: 1 });
        assert_eq!(timeline.active_tab_index(), 1);
    }

    #[test]
    fn tab_selected_out_of_bounds() {
        let mut timeline = Timeline::default();

        let _ = timeline.update(Message::TabSelected { index: 10 });

        // Should have no effect
        assert_eq!(timeline.active_tab_index(), 0);
    }

    #[test]
    fn next_tab_selected() {
        let mut timeline = Timeline::default();

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Start at Home (index 0)
        let _ = timeline.update(Message::TabSelected { index: 0 });
        assert_eq!(timeline.active_tab_index(), 0);

        // Move to next tab
        let _ = timeline.update(Message::NextTabSelected);
        assert_eq!(timeline.active_tab_index(), 1);

        // Try to move beyond last tab
        let _ = timeline.update(Message::NextTabSelected);
        assert_eq!(timeline.active_tab_index(), 1); // Should stay at last tab
    }

    #[test]
    fn previous_tab_selected() {
        let mut timeline = Timeline::default();

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Start at user timeline (index 1)
        assert_eq!(timeline.active_tab_index(), 1);

        // Move to previous tab
        let _ = timeline.update(Message::PreviousTabSelected);
        assert_eq!(timeline.active_tab_index(), 0);

        // Try to move before first tab
        let _ = timeline.update(Message::PreviousTabSelected);
        assert_eq!(timeline.active_tab_index(), 0); // Should stay at first tab
    }

    #[test]
    fn complex_scenario_multiple_tabs_and_notes() {
        let mut timeline = Timeline::default();

        // Add a user timeline tab
        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        // Add notes to Home tab
        let _ = timeline.update(Message::TabSelected { index: 0 });
        for i in 0..3 {
            let event = create_test_event(1000 + i, &format!("Home note {i}"));
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Home,
            });
        }

        // Add notes to user timeline tab
        for i in 3..6 {
            let event = create_test_event(2000 + i, &format!("User note {i}"));
            let _ = timeline.update(Message::NoteAddedToTab {
                event,
                feed: FeedKind::Author(pubkey),
            });
        }

        // Verify Home tab
        assert_eq!(timeline.tabs[0].len(), 3);

        // Verify user timeline tab
        assert_eq!(timeline.tabs[1].len(), 3);

        // Verify centralized storage
        assert_eq!(timeline.notes.len(), 6);

        // Switch to user timeline and select an item
        let _ = timeline.update(Message::TabSelected { index: 1 });
        let _ = timeline.update(Message::FirstItemSelected);
        assert_eq!(timeline.selected_index(), Some(0));

        // Switch back to Home - selection should be independent
        let _ = timeline.update(Message::TabSelected { index: 0 });
        assert_eq!(timeline.selected_index(), None);
    }

    #[test]
    fn last_tab_index_follows_the_tab_count() {
        let mut timeline = Timeline::default();
        assert_eq!(timeline.last_tab_index(), 0);

        let pubkey = PublicKey::from_slice(&[1u8; 32]).expect("Valid pubkey");
        let _ = timeline.update(Message::TabAdded {
            feed: FeedKind::Author(pubkey),
        });

        assert_eq!(timeline.last_tab_index(), 1);
    }
}
