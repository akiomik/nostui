use ratatui::{prelude::*, widgets::Paragraph};

use crate::domain::text::wrap_text;

const HEADING: &str = "Change your configuration before nostui 0.3.0, or it will not start:";

/// What in the configuration the next minor release refuses, and what to do about it.
///
/// It is on the screen for as long as the configuration is, rather than in the status
/// bar, where the next message would replace it.
pub struct NoticeWidget {
    text: String,
}

impl NoticeWidget {
    /// A notice `width` columns wide, or `None` when there is nothing to change.
    pub fn new(changes: &[String], width: u16) -> Option<Self> {
        if changes.is_empty() {
            return None;
        }

        let lines: Vec<String> = [HEADING.to_owned()]
            .into_iter()
            .chain(changes.iter().map(|change| format!("- {change}")))
            .map(|line| wrap_text(&line, width.into()))
            .collect();

        Some(Self {
            text: lines.join("\n"),
        })
    }

    /// The rows all of it takes.
    pub fn height(&self) -> u16 {
        u16::try_from(self.text.lines().count()).unwrap_or(u16::MAX)
    }
}

impl Widget for NoticeWidget {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Paragraph::new(self.text)
            .style(Style::default().fg(Color::Yellow))
            .render(area, buf);
    }
}
