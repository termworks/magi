//! Minimal right-gutter scrollbar thumb for overflowing transcripts.

use magi_tui::colour;
use magi_tui::scrollback::Scrollback;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// Paints a 1-column scrollbar thumb in the right gutter of `area` when `scrollback` overflows.
pub(super) fn draw(frame: &mut Frame<'_>, scrollback: &Scrollback, area: Rect) {
    let total = scrollback.len();
    let view = usize::from(area.height);
    if total <= view || area.height < 3 || area.width < 8 {
        return;
    }
    let thumb = (view.saturating_mul(view) / total).clamp(1, view);
    let max_scroll = total - view;
    let track = view - thumb;
    let top = (scrollback.hidden_above().min(max_scroll) * track)
        .checked_div(max_scroll)
        .unwrap_or(0);
    let x = area.x + area.width - 1;
    let style = Style::default().fg(colour::dim());
    let buf = frame.buffer_mut();
    for dy in top..top + thumb {
        let y = area.y + u16::try_from(dy).unwrap_or(0);
        if y < area.bottom()
            && let Some(cell) = buf.cell_mut((x, y))
        {
            cell.set_symbol("▕").set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn thumbs(total: usize, height: u16, scroll_up: usize) -> Vec<u16> {
        let mut sb = Scrollback::new();
        sb.set_len(total);
        let _ = sb.view(height);
        if scroll_up > 0 {
            sb.scroll_up(scroll_up);
            let _ = sb.view(height);
        }
        let mut term = Terminal::new(TestBackend::new(20, height)).expect("term");
        term.draw(|f| draw(f, &sb, f.area())).expect("draw");
        let buf = term.backend().buffer();
        (0..height)
            .filter(|&y| buf[(19, y)].symbol() == "▕")
            .collect()
    }

    #[test]
    fn hidden_when_transcript_fits() {
        assert!(thumbs(5, 10, 0).is_empty());
    }

    #[test]
    fn thumb_tracks_bottom_and_top() {
        let at_bottom = thumbs(100, 10, 0);
        assert_eq!(at_bottom.last().copied(), Some(9));
        let at_top = thumbs(100, 10, 100);
        assert_eq!(at_top.first().copied(), Some(0));
    }
}
