//! Interface events on their way from the app windows to the engine.
//!
//! A slider that moves sends a value on every frame, a callback that draws a plot takes many
//! frames. The callback therefore gets the newest value, not every value that piled up.
use matrust::engine::UiEvent;
use std::{collections::VecDeque, sync::mpsc::Receiver, time::Duration};

pub(super) struct UiEventQueue {
    incoming: Receiver<UiEvent>,
    waiting: VecDeque<UiEvent>,
}

impl UiEventQueue {
    pub(super) fn new(incoming: Receiver<UiEvent>) -> Self {
        Self {
            incoming,
            waiting: VecDeque::new(),
        }
    }

    /// The next event that still counts, without waiting.
    pub(super) fn try_next(&mut self) -> Option<UiEvent> {
        self.waiting.extend(self.incoming.try_iter());
        let mut event = self.waiting.pop_front()?;
        while let Some(next) = self.waiting.pop_front() {
            if !event.is_replaced_by(&next) {
                self.waiting.push_front(next);
                break;
            }
            event = next;
        }
        Some(event)
    }

    /// The next event that still counts; waits up to `timeout` for one.
    pub(super) fn next(&mut self, timeout: Duration) -> Option<UiEvent> {
        if let Some(event) = self.try_next() {
            return Some(event);
        }
        let first = self.incoming.recv_timeout(timeout).ok()?;
        self.waiting.push_back(first);
        self.try_next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrust::engine::UiLiveValue;
    use std::sync::mpsc;

    fn moved(key: usize, value: f64) -> UiEvent {
        UiEvent::Changing {
            key,
            value: UiLiveValue::Number(value),
        }
    }

    #[test]
    fn ui_window_only_the_newest_value_of_a_moving_slider_waits() {
        let (send, receive) = mpsc::channel();
        let mut queue = UiEventQueue::new(receive);
        for event in [
            moved(1, 10.),
            moved(1, 20.),
            moved(1, 30.),
            UiEvent::Slide { key: 1, value: 30. },
            moved(2, 5.),
            moved(1, 40.),
        ] {
            send.send(event).unwrap();
        }
        let seen: Vec<String> = std::iter::from_fn(|| queue.try_next())
            .map(|event| match event {
                UiEvent::Changing {
                    key,
                    value: UiLiveValue::Number(v),
                } => format!("moves {key} {v}"),
                UiEvent::Slide { key, value } => format!("ends {key} {value}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            seen,
            ["moves 1 30", "ends 1 30", "moves 2 5", "moves 1 40"],
            "values of the same slider in a row are one value; the end is never dropped"
        );
        assert!(queue.next(Duration::from_millis(1)).is_none());
        send.send(moved(1, 7.)).unwrap();
        assert!(queue.next(Duration::from_millis(1)).is_some());
    }
}
