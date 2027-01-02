use crate::{
    domain::{nostr::Profile, text::shorten_npub},
    model::{nostr_gateway::Connections, status_bar::StatusBar},
};

use nostr_sdk::prelude::*;
use ratatui::{prelude::*, widgets::Paragraph};

#[derive(Debug, Clone, PartialEq)]
pub struct ViewContext<'a> {
    pub user_pubkey: PublicKey,
    pub user_profile: Option<&'a Profile>,
    pub connections: Option<Connections>,
}

/// What is wrong with the connection to the relays, if anything is.
///
/// Said only while it is so, and not in the message line, where the next message would
/// replace it: what the timeline shows is out of date or has gaps for as long as it is.
fn connection_problem(connections: Connections) -> Option<Span<'static>> {
    let Connections {
        connecting,
        connected,
        down,
    } = connections;
    let red = Style::default().fg(Color::Red);
    let yellow = Style::default().fg(Color::Yellow);

    match (connecting, connected, down) {
        (0, 0, 0) => Some(Span::styled("no relays configured", red)),
        (0, _, 0) => None,
        (_, _, 0) => Some(Span::styled("connecting...", yellow)),
        (0, 0, _) => Some(Span::styled("not connected, retrying", red)),
        _ => Some(Span::styled(
            format!(
                "{connected} of {} relays connected",
                connecting + connected + down
            ),
            yellow,
        )),
    }
}

pub struct StatusBarWidget<'a> {
    status_bar: StatusBar,
    ctx: ViewContext<'a>,
}

impl<'a> StatusBarWidget<'a> {
    pub fn new(status_bar: StatusBar, ctx: ViewContext<'a>) -> Self {
        Self { status_bar, ctx }
    }

    pub fn user_name(&self) -> String {
        if let Some(profile) = self.ctx.user_profile {
            profile.name()
        } else {
            let Ok(npub) = self.ctx.user_pubkey.to_bech32();
            shorten_npub(npub)
        }
    }
}

impl<'a> Widget for StatusBarWidget<'a> {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        let layout = Layout::new(
            Direction::Vertical,
            [
                Constraint::Min(0),    // Main content area (not used by status bar)
                Constraint::Length(1), // User info line
                Constraint::Length(1), // Status message line
            ],
        )
        .split(area);

        // Render user info line
        let problem = Line::from_iter(self.ctx.connections.and_then(connection_problem));
        // The name gives way, with a column between the two.
        let problem_width = u16::try_from(problem.width()).unwrap_or(u16::MAX);
        let gap = u16::from(problem_width > 0);
        let [name_area, _, problem_area] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Max(gap),
            Constraint::Length(problem_width),
        ])
        .areas(layout[1]);
        let name_span = Span::styled(self.user_name(), Style::default().fg(Color::Gray).italic());
        Paragraph::new(name_span)
            .style(Style::default().bg(Color::Black))
            .render(name_area, buf);
        Paragraph::new(problem).render(problem_area, buf);

        // Render status message line
        let message = self.status_bar.message().unwrap_or_default();
        Paragraph::new(message).render(layout[2], buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::nostr::Profile,
        model::status_bar::{Line, Message, Source, Standing},
    };

    fn create_test_pubkey() -> PublicKey {
        // Use a fixed test public key
        PublicKey::from_hex("4d39c23b3b03bf99494df5f3a149c7908ae1bc7416807fdd6b34a31886eaae25")
            .expect("valid public key")
    }

    fn create_test_profile(
        pubkey: PublicKey,
        display_name: Option<&str>,
        name: Option<&str>,
    ) -> Profile {
        let mut metadata = Metadata::new();
        if let Some(dn) = display_name {
            metadata = metadata.display_name(dn);
        }
        if let Some(n) = name {
            metadata = metadata.name(n);
        }
        Profile::new(pubkey, Timestamp::now(), metadata)
    }

    #[test]
    fn new_keeps_the_status_bar_and_context_given() {
        let pubkey = create_test_pubkey();
        // Carrying a message, so a `new` that stored `StatusBar::default()` fails here.
        let mut status_bar = StatusBar::default();
        status_bar.update(Message::Written(Line {
            source: Source::Application,
            standing: Standing::Notice,
            label: String::from("Info"),
            text: String::from("Connected"),
        }));
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar.clone(), ctx.clone());
        assert_eq!(widget.status_bar, status_bar);
        assert_eq!(widget.ctx, ctx);
    }

    #[test]
    fn user_name_with_display_name() {
        let pubkey = create_test_pubkey();
        let profile = create_test_profile(pubkey, Some("Alice"), Some("alice"));
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        assert_eq!(widget.user_name(), "Alice");
    }

    #[test]
    fn user_name_with_handle_only() {
        let pubkey = create_test_pubkey();
        let profile = create_test_profile(pubkey, None, Some("alice"));
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        assert_eq!(widget.user_name(), "@alice");
    }

    #[test]
    fn user_name_without_profile() {
        let pubkey = create_test_pubkey();
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let user_name = widget.user_name();
        // Should return shortened npub
        assert!(user_name.contains(":"));
        assert_eq!(user_name.len(), 11); // "xxxxx:xxxxx" format
    }

    #[test]
    fn user_name_with_empty_profile_metadata() {
        let pubkey = create_test_pubkey();
        let profile = create_test_profile(pubkey, None, None);
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let user_name = widget.user_name();
        // Should fallback to npub (not shortened in Profile::name())
        assert!(user_name.starts_with("npub1"));
    }

    #[test]
    fn user_name_with_empty_string_display_name() {
        let pubkey = create_test_pubkey();
        let profile = create_test_profile(pubkey, Some(""), Some("alice"));
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        // Empty display_name should be ignored, fallback to handle
        assert_eq!(widget.user_name(), "@alice");
    }

    #[test]
    fn user_name_with_empty_string_name() {
        let pubkey = create_test_pubkey();
        let profile = create_test_profile(pubkey, Some("Alice"), Some(""));
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        // Should use display_name
        assert_eq!(widget.user_name(), "Alice");
    }

    #[test]
    fn user_name_priority() {
        let pubkey = create_test_pubkey();
        // Test priority: display_name > handle > npub
        let profile = create_test_profile(pubkey, Some("Display Name"), Some("handle"));
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        assert_eq!(widget.user_name(), "Display Name");
    }

    #[test]
    fn render_does_not_panic() {
        let pubkey = create_test_pubkey();
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 80, 3);
        let mut buffer = Buffer::empty(area);

        // Render should not panic
        widget.render(area, &mut buffer);
    }

    #[test]
    fn render_with_message() {
        let pubkey = create_test_pubkey();
        let mut status_bar = StatusBar::default();
        status_bar.update(Message::Written(Line {
            source: Source::Application,
            standing: Standing::Notice,
            label: "Info".to_string(),
            text: "Test message".to_string(),
        }));
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 80, 3);
        let mut buffer = Buffer::empty(area);

        // Render with message should not panic
        widget.render(area, &mut buffer);

        // Check that message appears in buffer
        let message_line = buffer.content()[160..240]
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(message_line.contains("[Info] Test message"));
    }

    #[test]
    fn render_with_error_message() {
        let pubkey = create_test_pubkey();
        let mut status_bar = StatusBar::default();
        status_bar.update(Message::Written(Line {
            source: Source::Application,
            standing: Standing::Failure,
            label: "Network".to_string(),
            text: "Connection failed".to_string(),
        }));
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 80, 3);
        let mut buffer = Buffer::empty(area);

        // Render with error message should not panic
        widget.render(area, &mut buffer);

        // Check that error message appears in buffer
        let message_line = buffer.content()[160..240]
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(message_line.contains("[ERR: Network] Connection failed"));
    }

    #[test]
    fn render_with_profile() {
        let pubkey = create_test_pubkey();
        let profile = create_test_profile(pubkey, Some("Alice"), Some("alice"));
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: Some(&profile),
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 80, 3);
        let mut buffer = Buffer::empty(area);

        // Render with profile should not panic
        widget.render(area, &mut buffer);

        // Check that user name appears in buffer
        let user_line = buffer.content()[80..160]
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(user_line.contains("Alice"));
    }

    #[test]
    fn render_empty_message() {
        let pubkey = create_test_pubkey();
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 80, 3);
        let mut buffer = Buffer::empty(area);

        // Render without message should not panic
        widget.render(area, &mut buffer);

        // Message line should be empty
        let message_line = buffer.content()[160..240]
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert_eq!(message_line.trim(), "");
    }

    #[test]
    fn render_small_area() {
        let pubkey = create_test_pubkey();
        let status_bar = StatusBar::default();
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 20, 3);
        let mut buffer = Buffer::empty(area);

        // Render with small area should not panic
        widget.render(area, &mut buffer);
    }

    #[test]
    fn render_large_area() {
        let pubkey = create_test_pubkey();
        let mut status_bar = StatusBar::default();
        status_bar.update(Message::Written(Line {
            source: Source::Application,
            standing: Standing::Notice,
            label: "Info".to_string(),
            text: "Test".to_string(),
        }));
        let ctx = ViewContext {
            user_pubkey: pubkey,
            user_profile: None,
            connections: None,
        };
        let widget = StatusBarWidget::new(status_bar, ctx);
        let area = Rect::new(0, 0, 200, 10);
        let mut buffer = Buffer::empty(area);

        // Render with large area should not panic
        widget.render(area, &mut buffer);
    }

    fn user_line(connections: Option<Connections>, width: u16) -> String {
        let ctx = ViewContext {
            user_pubkey: create_test_pubkey(),
            user_profile: None,
            connections,
        };
        let area = Rect::new(0, 0, width, 2);
        let mut buffer = Buffer::empty(area);
        StatusBarWidget::new(StatusBar::default(), ctx).render(area, &mut buffer);

        (0..width).map(|x| buffer[(x, 0)].symbol()).collect()
    }

    #[test]
    fn what_is_wrong_with_the_connection_is_beside_the_name() {
        for ((connecting, connected, down), expected) in [
            ((0, 0, 0), "no relays configured"),
            ((0, 2, 0), ""),
            ((2, 0, 0), "connecting..."),
            ((1, 1, 0), "connecting..."),
            ((0, 0, 2), "not connected, retrying"),
            ((1, 0, 1), "0 of 2 relays connected"),
            ((0, 1, 1), "1 of 2 relays connected"),
        ] {
            let connections = Connections {
                connecting,
                connected,
                down,
            };
            let name = user_line(None, 40).trim_end().to_owned();
            let gap = " ".repeat(40 - name.len() - expected.len());

            assert_eq!(
                user_line(Some(connections), 40),
                format!("{name}{gap}{expected}"),
                "{connections:?}"
            );
        }
    }

    #[test]
    fn the_name_gives_way_to_what_is_wrong() {
        let down = Connections {
            down: 1,
            ..Connections::default()
        };

        let line = user_line(Some(down), 28);

        assert!(line.ends_with(" not connected, retrying"), "{line:?}");
    }
}
