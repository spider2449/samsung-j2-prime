//! Power key decoding and timing, adapted from amazing-a32-os, and touch decoding.
//!
//! The logic takes the time as an argument and does no I/O, so it runs on the
//! host in unit tests.

use std::time::Duration;

/// Size of `struct input_event` on 32-bit ARM: a 32-bit `timeval`, then the type,
/// the code and the value.
pub const EVENT_LEN: usize = 16;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
/// The touch screen reports 2 slots; a few more cost nothing.
const MAX_SLOTS: usize = 10;
pub const KEY_POWER: u16 = 116;
const KEY_RELEASED: i32 = 0;
const KEY_PRESSED: i32 = 1;

const LONG_PRESS: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq)]
pub enum Action {
    ToggleScreen,
    PowerOff,
}

#[derive(Debug, PartialEq)]
pub enum PowerKeyEvent {
    Pressed,
    Released,
}

/// Splits a raw input event into its type, code and value.
fn decode(raw: &[u8; EVENT_LEN]) -> (u16, u16, i32) {
    (
        u16::from_ne_bytes([raw[8], raw[9]]),
        u16::from_ne_bytes([raw[10], raw[11]]),
        i32::from_ne_bytes([raw[12], raw[13], raw[14], raw[15]]),
    )
}

#[derive(Clone, Copy, Default)]
struct Slot {
    down: bool,
    x: i32,
    y: i32,
}

/// Tracks the touch screen, which reports multi-touch protocol B: each finger has a
/// slot, `ABS_MT_SLOT` picks the slot that the next values are for, a tracking ID of
/// -1 lifts its finger, and values that did not change are not sent again. There is
/// no `BTN_TOUCH`.
#[derive(Default)]
pub struct Touch {
    slots: [Slot; MAX_SLOTS],
    current: usize,
    /// The kernel's buffer overflowed, so the events up to the next report are lost.
    dropped: bool,
}

impl Touch {
    /// Applies a raw event. At the end of each report it returns the position of
    /// each finger on the screen, in slot order, which is empty once all are lifted.
    pub fn event(&mut self, raw: &[u8; EVENT_LEN]) -> Option<Vec<(i32, i32)>> {
        let (kind, code, value) = decode(raw);
        if self.dropped {
            // The lost events may have lifted a finger. Without asking the kernel
            // for each slot, the only safe state is no finger at all. A finger that
            // stayed down shows again once it is lifted and put back.
            if (kind, code) == (EV_SYN, SYN_REPORT) {
                self.dropped = false;
                self.slots = Default::default();
                return Some(Vec::new());
            }
            return None;
        }
        match (kind, code) {
            (EV_SYN, SYN_DROPPED) => self.dropped = true,
            (EV_SYN, SYN_REPORT) => {
                return Some(self.slots.iter().filter(|slot| slot.down).map(|slot| (slot.x, slot.y)).collect());
            }
            (EV_ABS, ABS_MT_SLOT) => self.current = usize::try_from(value).unwrap_or(usize::MAX),
            (EV_ABS, ABS_MT_TRACKING_ID) => self.change_slot(|slot| slot.down = value >= 0),
            (EV_ABS, ABS_MT_POSITION_X) => self.change_slot(|slot| slot.x = value),
            (EV_ABS, ABS_MT_POSITION_Y) => self.change_slot(|slot| slot.y = value),
            _ => {}
        }
        None
    }

    /// Changes the current slot. Values for a slot out of range are ignored.
    fn change_slot(&mut self, change: impl FnOnce(&mut Slot)) {
        if let Some(slot) = self.slots.get_mut(self.current) {
            change(slot);
        }
    }
}

/// Decodes any key event as its code and whether it was pressed. Auto-repeat and
/// other event types are `None`.
pub fn key_event(raw: &[u8; EVENT_LEN]) -> Option<(u16, bool)> {
    match decode(raw) {
        (EV_KEY, code, KEY_PRESSED) => Some((code, true)),
        (EV_KEY, code, KEY_RELEASED) => Some((code, false)),
        _ => None,
    }
}

/// Decodes a raw input event. Other keys, event types and auto-repeat are `None`.
pub fn parse_event(raw: &[u8; EVENT_LEN]) -> Option<PowerKeyEvent> {
    let (kind, code, value) = decode(raw);
    if kind != EV_KEY || code != KEY_POWER {
        return None;
    }
    match value {
        KEY_PRESSED => Some(PowerKeyEvent::Pressed),
        KEY_RELEASED => Some(PowerKeyEvent::Released),
        _ => None,
    }
}

/// Tracks one key press. `now` is any clock that never goes backwards.
#[derive(Default)]
pub struct PowerKey {
    pressed_at: Option<Duration>,
}

impl PowerKey {
    /// Applies a key event. A short press acts when the key is released.
    pub fn event(&mut self, event: PowerKeyEvent, now: Duration) -> Option<Action> {
        match event {
            PowerKeyEvent::Pressed => {
                self.pressed_at = Some(now);
                None
            }
            PowerKeyEvent::Released => self.pressed_at.take().map(|_| Action::ToggleScreen),
        }
    }

    /// Reports a long press as soon as the key has been held long enough.
    pub fn tick(&mut self, now: Duration) -> Option<Action> {
        let pressed_at = self.pressed_at?;
        if now.saturating_sub(pressed_at) >= LONG_PRESS {
            self.pressed_at = None;
            Some(Action::PowerOff)
        } else {
            None
        }
    }

    /// How long to wait for the next event before calling `tick`. `None` means
    /// that no key is held, so waiting forever is fine.
    pub fn wait_limit(&self, now: Duration) -> Option<Duration> {
        self.pressed_at
            .map(|pressed_at| LONG_PRESS.saturating_sub(now.saturating_sub(pressed_at)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn seconds(value: u64) -> Duration {
        Duration::from_secs(value)
    }

    fn raw(kind: u16, code: u16, value: i32) -> [u8; EVENT_LEN] {
        let mut raw = [0u8; EVENT_LEN];
        raw[8..10].copy_from_slice(&kind.to_ne_bytes());
        raw[10..12].copy_from_slice(&code.to_ne_bytes());
        raw[12..16].copy_from_slice(&value.to_ne_bytes());
        raw
    }

    fn feed(touch: &mut Touch, events: &[(u16, u16, i32)]) {
        for &(kind, code, value) in events {
            assert_eq!(touch.event(&raw(kind, code, value)), None);
        }
    }

    #[test]
    fn one_finger_moves_then_lifts() {
        let mut touch = Touch::default();
        feed(&mut touch, &[(3, 0x39, 2), (3, 0x30, 5), (3, 0x35, 517), (3, 0x36, 933)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![(517, 933)]));
        // Only the value that changed is sent.
        feed(&mut touch, &[(3, 0x36, 900)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![(517, 900)]));
        feed(&mut touch, &[(3, 0x39, -1)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![]));
    }

    #[test]
    fn two_fingers_in_their_slots() {
        // As captured on the phone: the second finger comes down in slot 1 in the
        // same report as the first, in slot 0.
        let mut touch = Touch::default();
        feed(&mut touch, &[(3, 0x39, 3), (3, 0x35, 415), (3, 0x36, 428), (3, 0x2f, 1), (3, 0x39, 4), (3, 0x35, 161), (3, 0x36, 565)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![(415, 428), (161, 565)]));
        feed(&mut touch, &[(3, 0x2f, 0), (3, 0x39, -1)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![(161, 565)]));
    }

    #[test]
    fn dropped_events_lift_every_finger() {
        let mut touch = Touch::default();
        feed(&mut touch, &[(3, 0x39, 1), (3, 0x35, 10)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![(10, 0)]));
        feed(&mut touch, &[(0, 3, 0), (3, 0x39, 5)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![]));
        // Events after the next report count again.
        feed(&mut touch, &[(3, 0x39, 6)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![(0, 0)]));
    }

    #[test]
    fn slots_out_of_range_are_ignored() {
        let mut touch = Touch::default();
        feed(&mut touch, &[(3, 0x2f, 50), (3, 0x39, 2), (3, 0x2f, -1), (3, 0x39, 3)]);
        assert_eq!(touch.event(&raw(0, 0, 0)), Some(vec![]));
    }

    #[test]
    fn decodes_only_power_key_changes() {
        assert_eq!(parse_event(&raw(1, 116, 1)), Some(PowerKeyEvent::Pressed));
        assert_eq!(parse_event(&raw(1, 116, 0)), Some(PowerKeyEvent::Released));
        // Auto-repeat, another key (Volume Down) and a sync event.
        assert_eq!(parse_event(&raw(1, 116, 2)), None);
        assert_eq!(parse_event(&raw(1, 114, 1)), None);
        assert_eq!(parse_event(&raw(0, 0, 0)), None);
    }

    #[test]
    fn decodes_any_key() {
        assert_eq!(key_event(&raw(1, 115, 1)), Some((115, true)));
        assert_eq!(key_event(&raw(1, 115, 0)), Some((115, false)));
        assert_eq!(key_event(&raw(1, 115, 2)), None);
        assert_eq!(key_event(&raw(3, 0x35, 1)), None);
    }

    #[test]
    fn short_press_toggles_on_release() {
        let mut key = PowerKey::default();
        assert_eq!(key.event(PowerKeyEvent::Pressed, seconds(10)), None);
        assert_eq!(key.tick(seconds(12)), None);
        assert_eq!(key.event(PowerKeyEvent::Released, seconds(12)), Some(Action::ToggleScreen));
        assert_eq!(key.wait_limit(seconds(12)), None);
    }

    #[test]
    fn long_press_powers_off_while_held_and_only_once() {
        let mut key = PowerKey::default();
        key.event(PowerKeyEvent::Pressed, seconds(10));
        assert_eq!(key.wait_limit(seconds(11)), Some(seconds(2)));
        assert_eq!(key.tick(seconds(13)), Some(Action::PowerOff));
        assert_eq!(key.tick(seconds(14)), None);
        assert_eq!(key.event(PowerKeyEvent::Released, seconds(15)), None);
    }

    #[test]
    fn release_without_press_does_nothing() {
        let mut key = PowerKey::default();
        assert_eq!(key.event(PowerKeyEvent::Released, seconds(1)), None);
    }
}
