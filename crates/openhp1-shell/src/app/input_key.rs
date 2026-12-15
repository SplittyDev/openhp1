//! Held input as Unreal `EInputKey` values.
//!
//! The values come from the `EInputKey` enum in HP2's shipped `Engine.u`.
//! Shipped bytecode queries `GetCurrentKeyState` only for the three mouse
//! buttons. How the original viewport fills the table for keyboard keys
//! (generic or left/right modifiers, virtual keys or scan codes) has not been
//! traced, so keyboard keys are not reported yet.

use winit::event::MouseButton;

pub(super) fn mouse_input_key(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Middle => Some(4),
        _ => None,
    }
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
}
