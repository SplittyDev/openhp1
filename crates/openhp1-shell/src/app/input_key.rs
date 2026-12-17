//! Held input as Unreal `EInputKey` values.
//!
//! The values come from the `EInputKey` enum in HP2's shipped `Engine.u`.
//! Shipped bytecode queries `GetCurrentKeyState` only for the three mouse
//! buttons. How the original viewport fills the table for keyboard keys
//! (generic or left/right modifiers, virtual keys or scan codes) has not been
//! traced, so keyboard keys are not reported yet.

use winit::{event::MouseButton, keyboard::KeyCode};

/// `IST_Press`, `IST_Release`, and `IST_Axis` from HP2's `EInputAction`.
pub(super) const INPUT_PRESS: u8 = 1;
pub(super) const INPUT_RELEASE: u8 = 3;
pub(super) const INPUT_AXIS: u8 = 4;
/// `IK_MouseX`, `IK_MouseY`, `IK_MouseW`, `IK_MouseWheelUp`, and
/// `IK_MouseWheelDown`.
pub(super) const MOUSE_X: u8 = 0xe4;
pub(super) const MOUSE_Y: u8 = 0xe5;
pub(super) const MOUSE_W: u8 = 0xe7;
pub(super) const MOUSE_WHEEL_UP: u8 = 0xec;
pub(super) const MOUSE_WHEEL_DOWN: u8 = 0xed;

pub(super) fn mouse_input_key(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Middle => Some(4),
        _ => None,
    }
}

/// The `EInputKey` a key event carries. HP2's `WinDrv.dll` passes a
/// `WM_KEYDOWN` or `WM_KEYUP` message's virtual-key code through unchanged
/// (`0x1110ba40`, `0x1110baec`), and the enum's values are those codes, so
/// both Shift keys report `IK_Shift`, both Ctrl keys `IK_Ctrl`, and both Alt
/// keys `IK_Alt`.
pub(super) fn keyboard_input_key(key: KeyCode) -> Option<u8> {
    use KeyCode::*;
    let letter = |offset: u8| Some(0x41 + offset);
    Some(match key {
        Backspace => 0x08,
        Tab => 0x09,
        Enter | NumpadEnter => 0x0d,
        ShiftLeft | ShiftRight => 0x10,
        ControlLeft | ControlRight => 0x11,
        AltLeft | AltRight => 0x12,
        Pause => 0x13,
        CapsLock => 0x14,
        Escape => 0x1b,
        Space => 0x20,
        PageUp => 0x21,
        PageDown => 0x22,
        End => 0x23,
        Home => 0x24,
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        PrintScreen => 0x2c,
        Insert => 0x2d,
        Delete => 0x2e,
        Digit0 => 0x30,
        Digit1 => 0x31,
        Digit2 => 0x32,
        Digit3 => 0x33,
        Digit4 => 0x34,
        Digit5 => 0x35,
        Digit6 => 0x36,
        Digit7 => 0x37,
        Digit8 => 0x38,
        Digit9 => 0x39,
        KeyA => return letter(0),
        KeyB => return letter(1),
        KeyC => return letter(2),
        KeyD => return letter(3),
        KeyE => return letter(4),
        KeyF => return letter(5),
        KeyG => return letter(6),
        KeyH => return letter(7),
        KeyI => return letter(8),
        KeyJ => return letter(9),
        KeyK => return letter(10),
        KeyL => return letter(11),
        KeyM => return letter(12),
        KeyN => return letter(13),
        KeyO => return letter(14),
        KeyP => return letter(15),
        KeyQ => return letter(16),
        KeyR => return letter(17),
        KeyS => return letter(18),
        KeyT => return letter(19),
        KeyU => return letter(20),
        KeyV => return letter(21),
        KeyW => return letter(22),
        KeyX => return letter(23),
        KeyY => return letter(24),
        KeyZ => return letter(25),
        Numpad0 => 0x60,
        Numpad1 => 0x61,
        Numpad2 => 0x62,
        Numpad3 => 0x63,
        Numpad4 => 0x64,
        Numpad5 => 0x65,
        Numpad6 => 0x66,
        Numpad7 => 0x67,
        Numpad8 => 0x68,
        Numpad9 => 0x69,
        NumpadMultiply => 0x6a,
        NumpadAdd => 0x6b,
        NumpadSubtract => 0x6d,
        NumpadDecimal => 0x6e,
        NumpadDivide => 0x6f,
        F1 => 0x70,
        F2 => 0x71,
        F3 => 0x72,
        F4 => 0x73,
        F5 => 0x74,
        F6 => 0x75,
        F7 => 0x76,
        F8 => 0x77,
        F9 => 0x78,
        F10 => 0x79,
        F11 => 0x7a,
        F12 => 0x7b,
        NumLock => 0x90,
        ScrollLock => 0x91,
        Semicolon => 0xba,
        Equal => 0xbb,
        Comma => 0xbc,
        Minus => 0xbd,
        Period => 0xbe,
        Slash => 0xbf,
        Backquote => 0xc0,
        BracketLeft => 0xdb,
        Backslash => 0xdc,
        BracketRight => 0xdd,
        Quote => 0xde,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_mouse_buttons_to_engine_input_keys() {
        assert_eq!(mouse_input_key(MouseButton::Left), Some(1));
        assert_eq!(mouse_input_key(MouseButton::Right), Some(2));
        assert_eq!(mouse_input_key(MouseButton::Middle), Some(4));
        assert_eq!(mouse_input_key(MouseButton::Back), None);
    }

    #[test]
    fn maps_keys_to_their_virtual_key_codes() {
        assert_eq!(keyboard_input_key(KeyCode::Escape), Some(0x1b));
        assert_eq!(keyboard_input_key(KeyCode::NumpadEnter), Some(0x0d));
        assert_eq!(keyboard_input_key(KeyCode::ShiftRight), Some(0x10));
        assert_eq!(keyboard_input_key(KeyCode::KeyA), Some(0x41));
        assert_eq!(keyboard_input_key(KeyCode::KeyZ), Some(0x5a));
        assert_eq!(keyboard_input_key(KeyCode::F12), Some(0x7b));
        assert_eq!(keyboard_input_key(KeyCode::Quote), Some(0xde));
        assert_eq!(keyboard_input_key(KeyCode::Fn), None);
    }
}
