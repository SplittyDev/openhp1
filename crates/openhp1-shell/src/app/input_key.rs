//! Physical keys and mouse buttons as Unreal `EInputKey` values.
//!
//! The values come from the `EInputKey` enum in the shipped `Engine.u`. They
//! equal the Windows virtual-key codes the original viewport receives, so the
//! modifier keys report the generic `IK_Shift`, `IK_Ctrl`, and `IK_Alt` that
//! `WM_KEYDOWN` delivers.

use winit::{event::MouseButton, keyboard::KeyCode};

pub(super) fn mouse_input_key(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Middle => Some(4),
        _ => None,
    }
}

pub(super) fn keyboard_input_key(code: KeyCode) -> Option<u8> {
    use KeyCode::*;
    let key = match code {
        Backspace => 8,
        Tab => 9,
        Enter | NumpadEnter => 13,
        ShiftLeft | ShiftRight => 16,
        ControlLeft | ControlRight => 17,
        AltLeft | AltRight => 18,
        Pause => 19,
        CapsLock => 20,
        Escape => 27,
        Space => 32,
        PageUp => 33,
        PageDown => 34,
        End => 35,
        Home => 36,
        ArrowLeft => 37,
        ArrowUp => 38,
        ArrowRight => 39,
        ArrowDown => 40,
        PrintScreen => 44,
        Insert => 45,
        Delete => 46,
        Digit0 => 48,
        Digit1 => 49,
        Digit2 => 50,
        Digit3 => 51,
        Digit4 => 52,
        Digit5 => 53,
        Digit6 => 54,
        Digit7 => 55,
        Digit8 => 56,
        Digit9 => 57,
        KeyA => 65,
        KeyB => 66,
        KeyC => 67,
        KeyD => 68,
        KeyE => 69,
        KeyF => 70,
        KeyG => 71,
        KeyH => 72,
        KeyI => 73,
        KeyJ => 74,
        KeyK => 75,
        KeyL => 76,
        KeyM => 77,
        KeyN => 78,
        KeyO => 79,
        KeyP => 80,
        KeyQ => 81,
        KeyR => 82,
        KeyS => 83,
        KeyT => 84,
        KeyU => 85,
        KeyV => 86,
        KeyW => 87,
        KeyX => 88,
        KeyY => 89,
        KeyZ => 90,
        Numpad0 => 96,
        Numpad1 => 97,
        Numpad2 => 98,
        Numpad3 => 99,
        Numpad4 => 100,
        Numpad5 => 101,
        Numpad6 => 102,
        Numpad7 => 103,
        Numpad8 => 104,
        Numpad9 => 105,
        NumpadMultiply => 106,
        NumpadAdd => 107,
        NumpadSubtract => 109,
        NumpadDecimal => 110,
        NumpadDivide => 111,
        F1 => 112,
        F2 => 113,
        F3 => 114,
        F4 => 115,
        F5 => 116,
        F6 => 117,
        F7 => 118,
        F8 => 119,
        F9 => 120,
        F10 => 121,
        F11 => 122,
        F12 => 123,
        F13 => 124,
        F14 => 125,
        F15 => 126,
        F16 => 127,
        F17 => 128,
        F18 => 129,
        F19 => 130,
        F20 => 131,
        F21 => 132,
        F22 => 133,
        F23 => 134,
        F24 => 135,
        NumLock => 144,
        ScrollLock => 145,
        Semicolon => 186,
        Equal => 187,
        Comma => 188,
        Minus => 189,
        Period => 190,
        Slash => 191,
        Backquote => 192,
        BracketLeft => 219,
        Backslash => 220,
        BracketRight => 221,
        Quote => 222,
        _ => return None,
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_mouse_buttons_and_keys_to_engine_input_keys() {
        assert_eq!(mouse_input_key(MouseButton::Left), Some(1));
        assert_eq!(mouse_input_key(MouseButton::Right), Some(2));
        assert_eq!(mouse_input_key(MouseButton::Middle), Some(4));
        assert_eq!(mouse_input_key(MouseButton::Back), None);
        assert_eq!(keyboard_input_key(KeyCode::KeyA), Some(65));
        assert_eq!(keyboard_input_key(KeyCode::ShiftRight), Some(16));
        assert_eq!(keyboard_input_key(KeyCode::Semicolon), Some(186));
        assert_eq!(keyboard_input_key(KeyCode::F24), Some(135));
        assert_eq!(keyboard_input_key(KeyCode::Fn), None);
    }
}
