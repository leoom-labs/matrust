use eframe::egui;

/// A text field takes the focus only after it has read the keys of the frame, so
/// a letter that arrives in the same frame as the click is lost, or lands behind
/// the letters typed after it. A slow frame makes that likely. The keys behind a
/// click wait here for the next frame.
#[derive(Default)]
pub(super) struct KeysAfterClicks {
    waiting: std::collections::HashMap<egui::ViewportId, Vec<egui::Event>>,
}

/// Does a text field read this event? Shortcuts such as Ctrl+S go to the window,
/// which handles them in the frame they arrive in.
fn is_typing(event: &egui::Event) -> bool {
    use egui::Key;
    match event {
        egui::Event::Text(_)
        | egui::Event::Ime(_)
        | egui::Event::Paste(_)
        | egui::Event::Copy
        | egui::Event::Cut => true,
        egui::Event::Key { key, modifiers, .. } => {
            !(modifiers.command || modifiers.ctrl || modifiers.mac_cmd)
                || matches!(
                    key,
                    Key::A
                        | Key::C
                        | Key::V
                        | Key::X
                        | Key::Y
                        | Key::Z
                        | Key::Backspace
                        | Key::Delete
                        | Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Home
                        | Key::End
                )
        }
        _ => false,
    }
}

/// Index of the first key event for a text field behind a mouse button event.
fn first_key_after_click(events: &[egui::Event]) -> Option<usize> {
    let click = events
        .iter()
        .position(|e| matches!(e, egui::Event::PointerButton { .. }))?;
    let key = events[click..].iter().position(is_typing)?;
    Some(click + key)
}

impl egui::Plugin for KeysAfterClicks {
    fn debug_name(&self) -> &'static str {
        "keys after clicks"
    }
    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(mut events) = self.waiting.remove(&input.viewport_id) {
            events.append(&mut input.events);
            input.events = events;
        }
        if let Some(at) = first_key_after_click(&input.events) {
            self.waiting
                .insert(input.viewport_id, input.events.split_off(at));
            ctx.request_repaint_of(input.viewport_id);
        }
    }
}

/// How long a finger rests on the screen before it opens the context menu.
const TOUCH_HOLD: f64 = 0.8;

/// Longest press that still counts as a click, for the input of one frame; `None`
/// leaves it as it is. A mouse button may stay down as long as the hand likes, as in
/// other desktop programs. With a limit, one slow frame between press and release is
/// also enough to lose the click.
fn click_limit(events: &[egui::Event]) -> Option<f64> {
    if events
        .iter()
        .any(|e| matches!(e, egui::Event::Touch { .. }))
    {
        return Some(TOUCH_HOLD);
    }
    events
        .iter()
        .any(|e| matches!(e, egui::Event::PointerButton { pressed: true, .. }))
        .then_some(f64::INFINITY)
}

/// Lets a held mouse button still click, and keeps press-and-hold for touch screens.
#[derive(Default)]
pub(super) struct HeldClicks;

impl egui::Plugin for HeldClicks {
    fn debug_name(&self) -> &'static str {
        "held clicks"
    }
    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(limit) = click_limit(&input.events) {
            ctx.options_mut(|o| o.input_options.max_click_duration = limit);
        }
    }
}

/// Reject malformed wheel deltas before egui performs vector arithmetic.
pub(super) fn sanitize(input: &mut egui::RawInput) {
    input.events.retain(
        |event| !matches!(event, egui::Event::MouseWheel { delta, .. } if !delta.is_finite()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Clicks (left, context menu) on a button after a press held for two seconds.
    fn held_two_seconds(touch: bool) -> (bool, bool) {
        let ctx = egui::Context::default();
        ctx.add_plugin(HeldClicks);
        let at = egui::pos2(40.0, 20.0);
        let finger = |phase| egui::Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(1),
            phase,
            pos: at,
            force: None,
        };
        let mut seen = (false, false);
        let mut frame = |time: f64, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 100.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(raw, |ui| {
                let button = ui.put(
                    egui::Rect::from_min_size(egui::pos2(10.0, 5.0), egui::vec2(80.0, 30.0)),
                    egui::Button::new("OK"),
                );
                seen.0 |= button.clicked();
                seen.1 |= button.secondary_clicked();
            });
        };
        let mut down = vec![egui::Event::PointerMoved(at), press(at, true)];
        let mut up = vec![press(at, false)];
        if touch {
            down.insert(0, finger(egui::TouchPhase::Start));
            up.insert(0, finger(egui::TouchPhase::End));
        }
        frame(0.0, vec![egui::Event::PointerMoved(at)]);
        frame(0.1, down);
        frame(1.0, Vec::new());
        frame(2.1, up);
        frame(2.2, Vec::new());
        seen
    }

    #[test]
    fn a_mouse_button_held_for_seconds_still_clicks() {
        assert_eq!(held_two_seconds(false), (true, false));
    }

    #[test]
    fn a_resting_finger_opens_the_context_menu_instead() {
        assert_eq!(held_two_seconds(true), (false, true));
    }
}
