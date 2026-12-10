//! Event batching helpers for the terminal driver loop.

use crate::app::App;
use crossterm::event::{Event, EventStream, MouseEventKind};
use magi_proto::HarnessEvent;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use tokio::sync::mpsc;
use tokio_stream::Stream;

const MAX_TERMINAL_BATCH: usize = 64;
const MAX_HARNESS_BATCH: usize = 256;

/// Pulls up to `MAX_TERMINAL_BATCH` ready events, collapsing redundant move, drag, and resize runs.
pub(super) fn drain_terminal(first: Event, stream: &mut EventStream) -> Vec<Event> {
    let mut batch = Vec::with_capacity(8);
    push_coalesced(&mut batch, first);
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    for _ in 1..MAX_TERMINAL_BATCH {
        match Pin::new(&mut *stream).poll_next(&mut cx) {
            Poll::Ready(Some(Ok(event))) => push_coalesced(&mut batch, event),
            _ => break,
        }
    }
    batch
}

fn push_coalesced(batch: &mut Vec<Event>, next: Event) {
    if let Some(prev) = batch.last_mut() {
        let replace = match (&*prev, &next) {
            (Event::Resize(..), Event::Resize(..)) => true,
            (Event::Mouse(a), Event::Mouse(b)) => {
                matches!(
                    (a.kind, b.kind),
                    (MouseEventKind::Moved, MouseEventKind::Moved)
                ) || matches!(
                    (a.kind, b.kind),
                    (MouseEventKind::Drag(ba), MouseEventKind::Drag(bb)) if ba == bb
                )
            }
            _ => false,
        };
        if replace {
            *prev = next;
            return;
        }
    }
    batch.push(next);
}

/// Applies `first` plus any queued harness events, returning `true` when every event was a delta.
pub(super) fn drain_harness(
    first: HarnessEvent,
    rx: &mut mpsc::Receiver<HarnessEvent>,
    app: &mut App,
) -> bool {
    let mut only_deltas = matches!(first, HarnessEvent::AssistantDelta { .. });
    app.apply(first);
    for _ in 1..MAX_HARNESS_BATCH {
        match rx.try_recv() {
            Ok(next) => {
                only_deltas &= matches!(next, HarnessEvent::AssistantDelta { .. });
                app.apply(next);
            }
            Err(_) => break,
        }
    }
    only_deltas
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent};

    fn moved(col: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn coalesces_adjacent_mouse_moves_and_resizes() {
        let mut batch = Vec::new();
        push_coalesced(&mut batch, moved(1, 1));
        push_coalesced(&mut batch, moved(2, 2));
        push_coalesced(&mut batch, moved(5, 3));
        push_coalesced(
            &mut batch,
            Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
        );
        push_coalesced(&mut batch, Event::Resize(80, 24));
        push_coalesced(&mut batch, Event::Resize(120, 40));
        assert_eq!(batch.len(), 3);
        assert!(matches!(batch[0], Event::Mouse(m) if m.column == 5 && m.row == 3));
        assert!(matches!(batch[1], Event::Key(_)));
        assert_eq!(batch[2], Event::Resize(120, 40));
    }

    #[test]
    fn preserves_wheel_and_drag_boundaries() {
        let mut batch = Vec::new();
        let drag = |col| {
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: col,
                row: 1,
                modifiers: KeyModifiers::NONE,
            })
        };
        let wheel = Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        push_coalesced(&mut batch, drag(1));
        push_coalesced(&mut batch, drag(4));
        push_coalesced(&mut batch, wheel.clone());
        push_coalesced(&mut batch, wheel);
        assert_eq!(batch.len(), 3);
        assert!(matches!(batch[0], Event::Mouse(m) if m.column == 4));
    }
}
