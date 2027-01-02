//! Component collection and management
//!
//! This module defines the component structure for the hybrid Tears pattern.
//! Components are stateless renderers that receive state as parameters.

use ratatui::prelude::*;

use crate::{
    application::state::AppState,
    presentation::widgets::{
        notice::NoticeWidget,
        status_bar::{StatusBarWidget, ViewContext as StatusBarViewContext},
    },
};

pub mod home;

pub use home::HomeComponent;

const STATUS_BAR_HEIGHT: u16 = 2;

/// The tab bar, and below it a note, whose lower half the composer covers with its border
/// and one line of the draft.
const MIN_MAIN_HEIGHT: u16 = 7;

/// Collection of all components
///
/// This struct holds instances of all components used in the application.
/// Components are stateless and receive state as parameters during render.
pub struct Components {
    pub home: HomeComponent,
}

impl Components {
    /// Create a new component collection
    pub fn new() -> Self {
        Self {
            home: HomeComponent::new(),
        }
    }

    /// Render all components
    ///
    /// This is the main rendering entry point that delegates to individual components.
    pub fn render(&mut self, frame: &mut Frame, state: &AppState) {
        let area = frame.area();

        // At most a third of the screen, so that a long one leaves room for the timeline.
        // On a low one, only what the status bar and a line of a draft do not need.
        let notice = NoticeWidget::new(&state.config.config.before_0_3_0, area.width);
        let notice_height = notice.as_ref().map_or(0, |notice| {
            let room = area
                .height
                .saturating_sub(STATUS_BAR_HEIGHT + MIN_MAIN_HEIGHT);
            notice.height().min(area.height / 3).min(room)
        });

        // Create layout: [main area, notice, status bar (2 rows)]
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![
                Constraint::Min(0),                // Main area (home)
                Constraint::Length(notice_height), // What to change in the configuration
                Constraint::Length(STATUS_BAR_HEIGHT),
            ])
            .split(area);

        // Render home component in main area
        self.home.view(state, frame, layout[0]);

        if let Some(notice) = notice {
            frame.render_widget(notice, layout[1]);
        }

        // Render status bar at bottom
        let status_bar_ctx = StatusBarViewContext {
            user_pubkey: state.user.current_user_pubkey(),
            user_profile: state.user.current_user(),
            connections: state.nostr.connections(),
        };
        let status_bar = StatusBarWidget::new(state.status_bar.clone(), status_bar_ctx);
        frame.render_widget(status_bar, layout[2]);
    }
}

impl Default for Components {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use crate::model::editor::Message as EditorMessage;
    use crate::model::status_bar::{Line, Message as StatusBarMessage, Source, Standing};

    use super::*;

    /// #527 removed the FPS counter, and with it the one-line row it was given at
    /// the top of the screen. That line belongs to the timeline now, so the home
    /// component starts at row 0 and the status bar still ends at the bottom.
    ///
    /// Both halves matter: dropping the row re-indexed the layout under the status
    /// bar as well, so a test that only looked at the top would not notice the
    /// bottom pane moving.
    #[test]
    fn home_component_starts_at_the_top_row() {
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).expect("test terminal");
        let mut components = Components::new();
        let mut state = AppState::default();
        state.status_bar.update(StatusBarMessage::Written(Line {
            source: Source::NowPlaying,
            standing: Standing::Notice,
            label: "Probe".to_owned(),
            text: "probe message".to_owned(),
        }));

        terminal
            .draw(|frame| components.render(frame, &state))
            .expect("draw should not fail");

        let buffer = terminal.backend().buffer().clone();
        let row = |y: u16| -> String { (0..40).map(|x| buffer[(x, y)].symbol()).collect() };

        assert!(
            row(0).contains("Home"),
            "expected the tab bar on the top row, got: {}",
            row(0)
        );
        assert!(
            row(2).contains("No notes to display"),
            "expected the timeline below it, got: {}",
            row(2)
        );
        assert!(
            row(7).contains("[Probe] probe message"),
            "expected the status bar on the bottom row, got: {}",
            row(7)
        );
    }

    fn screen(state: &AppState, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal
            .draw(|frame| Components::new().render(frame, state))
            .expect("draw should not fail");

        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
                row.trim_end().to_owned()
            })
            .collect()
    }

    fn state_to_change(changes: &[&str]) -> AppState<'static> {
        let mut state = AppState::default();
        state.config.config.before_0_3_0 = changes.iter().map(|&c| c.to_owned()).collect();

        state
    }

    #[test]
    fn what_to_change_is_wrapped_above_the_status_bar() {
        let state = state_to_change(&["rename `privatekey` to `key`"]);

        assert_eq!(
            screen(&state, 29, 18)[11..16],
            [
                "Change your configuration bef",
                "ore nostui 0.3.0, or it will",
                "not start:",
                "- rename `privatekey` to `key",
                "`",
            ]
        );
    }

    #[test]
    fn a_long_list_of_changes_leaves_two_thirds_of_the_screen() {
        let state = state_to_change(&["one", "two", "three", "four", "five", "six"]);
        let screen = screen(&state, 70, 18);

        assert_eq!(screen[9], "");
        assert_eq!(
            screen[10..16],
            [
                "Change your configuration before nostui 0.3.0, or it will not start:",
                "- one",
                "- two",
                "- three",
                "- four",
                "- five",
            ]
        );
    }

    /// Every retired action on several keys, on any terminal where nostui can be used
    /// without the list.
    #[test]
    fn a_long_list_of_changes_hides_neither_the_timeline_nor_the_draft_on_a_low_terminal() {
        let bindings = ["<Ctrl-z> (Suspend)"; 30].join(", ");
        let mut state = state_to_change(&["rename `privatekey` to `key`", &bindings]);
        let shows = |state: &AppState, height, text: &str| {
            screen(state, 80, height)
                .iter()
                .any(|row| row.contains(text))
        };

        for height in 9..=40 {
            assert!(
                shows(&state, height, "No notes to display"),
                "no timeline at {height} rows"
            );
        }

        state.editor.update(EditorMessage::ComposingStarted);
        for c in "a draft".chars() {
            state.editor.update(EditorMessage::KeyEventReceived {
                event: KeyEvent::from(KeyCode::Char(c)),
            });
        }
        for height in 9..=40 {
            assert!(
                shows(&state, height, "a draft"),
                "no draft at {height} rows"
            );
        }
        // From here on there is room for the list as well.
        for height in 10..=40 {
            assert!(
                shows(&state, height, "Change your configuration"),
                "no list at {height} rows"
            );
        }
    }
}
