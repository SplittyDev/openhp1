//! Movement axes and input buttons for held keys, resolved from the active
//! `[Engine.Input]` bindings the way UE1's `UInput` executes them.

use winit::{event::MouseButton, keyboard::KeyCode};

/// `UInput::ReadInput` scales keyboard axis presses by 20 before
/// `PlayerInput` reads them.
const KEY_AXIS_SCALE: f32 = 20.0;
/// UE1's `UInput` alias table size.
const ALIAS_COUNT: usize = 40;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct MovementAxes {
    pub base_x: f32,
    pub base_y: f32,
    pub strafe: f32,
}

impl MovementAxes {
    fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn add(&mut self, other: Self) {
        self.base_x += other.base_x;
        self.base_y += other.base_y;
        self.strafe += other.strafe;
    }
}

/// The original key names the shell reads movement bindings for, each with
/// the desktop key that reports it.
const ARROW_KEYS: [(KeyCode, &str); 4] = [
    (KeyCode::ArrowUp, "Up"),
    (KeyCode::ArrowDown, "Down"),
    (KeyCode::ArrowLeft, "Left"),
    (KeyCode::ArrowRight, "Right"),
];

/// Letter keys with their own bindings. When a game's configuration gives
/// one no movement axis (HP1 leaves W and D empty and binds A to broom boost),
/// the shell keeps it as a convenience copy of the matching arrow key.
const LETTER_KEYS: [(KeyCode, &str, KeyCode); 4] = [
    (KeyCode::KeyW, "W", KeyCode::ArrowUp),
    (KeyCode::KeyS, "S", KeyCode::ArrowDown),
    (KeyCode::KeyA, "A", KeyCode::ArrowLeft),
    (KeyCode::KeyD, "D", KeyCode::ArrowRight),
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct KeyAxes {
    keys: Vec<(KeyCode, MovementAxes)>,
}

impl Default for KeyAxes {
    /// HP1's shipped `DefUser.ini` bindings: `Up=MoveForward`,
    /// `Down=MoveBackward`, `Left=RotLeft | StrafeLeft`, and
    /// `Right=RotRight | StrafeRight`.
    fn default() -> Self {
        let up = axes(0.0, 300.0, 0.0);
        let down = axes(0.0, -150.0, 0.0);
        let left = axes(-150.0, 0.0, -300.0);
        let right = axes(150.0, 0.0, 300.0);
        Self {
            keys: vec![
                (KeyCode::ArrowUp, up),
                (KeyCode::ArrowDown, down),
                (KeyCode::ArrowLeft, left),
                (KeyCode::ArrowRight, right),
                (KeyCode::KeyW, up),
                (KeyCode::KeyS, down),
                (KeyCode::KeyA, left),
                (KeyCode::KeyD, right),
            ],
        }
    }
}

fn axes(base_x: f32, base_y: f32, strafe: f32) -> MovementAxes {
    MovementAxes {
        base_x: base_x * KEY_AXIS_SCALE,
        base_y: base_y * KEY_AXIS_SCALE,
        strafe: strafe * KEY_AXIS_SCALE,
    }
}

impl KeyAxes {
    /// Resolves each movement key's binding from `[Engine.Input]` values.
    /// `lookup` returns the configured value of a key in that section.
    pub(super) fn from_config(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let aliases = (0..ALIAS_COUNT)
            .filter_map(|index| lookup(&format!("Aliases[{index}]")))
            .filter_map(|value| parse_alias(&value))
            .collect::<Vec<_>>();
        let binding = |name: &str| {
            lookup(name)
                .map(|value| binding_axes(&value, &aliases))
                .unwrap_or_default()
        };
        let mut keys = ARROW_KEYS
            .iter()
            .map(|&(key, name)| (key, binding(name)))
            .collect::<Vec<_>>();
        for (key, name, arrow) in LETTER_KEYS {
            let own = binding(name);
            let axes = if own.is_empty() {
                keys.iter()
                    .find(|(candidate, _)| *candidate == arrow)
                    .map(|(_, axes)| *axes)
                    .unwrap_or_default()
            } else {
                own
            };
            keys.push((key, axes));
        }
        Self { keys }
    }

    pub(super) fn held(&self, held: impl Fn(KeyCode) -> bool) -> MovementAxes {
        let mut total = MovementAxes::default();
        for &(key, axes) in &self.keys {
            if held(key) {
                total.add(axes);
            }
        }
        total
    }
}

/// Keyboard keys by their `[Engine.Input]` names (`EInputKey` without the
/// `IK_` prefix). Left and right modifiers both report the generic key.
const KEYBOARD_KEYS: [(KeyCode, &str); 58] = [
    (KeyCode::Enter, "Enter"),
    (KeyCode::NumpadEnter, "Enter"),
    (KeyCode::Tab, "Tab"),
    (KeyCode::Space, "Space"),
    (KeyCode::Backspace, "Backspace"),
    (KeyCode::ShiftLeft, "Shift"),
    (KeyCode::ShiftRight, "Shift"),
    (KeyCode::ControlLeft, "Ctrl"),
    (KeyCode::ControlRight, "Ctrl"),
    (KeyCode::AltLeft, "Alt"),
    (KeyCode::AltRight, "Alt"),
    (KeyCode::ArrowUp, "Up"),
    (KeyCode::ArrowDown, "Down"),
    (KeyCode::ArrowLeft, "Left"),
    (KeyCode::ArrowRight, "Right"),
    (KeyCode::Slash, "Slash"),
    (KeyCode::Digit0, "0"),
    (KeyCode::Digit1, "1"),
    (KeyCode::Digit2, "2"),
    (KeyCode::Digit3, "3"),
    (KeyCode::Digit4, "4"),
    (KeyCode::Digit5, "5"),
    (KeyCode::Digit6, "6"),
    (KeyCode::Digit7, "7"),
    (KeyCode::Digit8, "8"),
    (KeyCode::Digit9, "9"),
    (KeyCode::KeyA, "A"),
    (KeyCode::KeyB, "B"),
    (KeyCode::KeyC, "C"),
    (KeyCode::KeyD, "D"),
    (KeyCode::KeyE, "E"),
    (KeyCode::KeyF, "F"),
    (KeyCode::KeyG, "G"),
    (KeyCode::KeyH, "H"),
    (KeyCode::KeyI, "I"),
    (KeyCode::KeyJ, "J"),
    (KeyCode::KeyK, "K"),
    (KeyCode::KeyL, "L"),
    (KeyCode::KeyM, "M"),
    (KeyCode::KeyN, "N"),
    (KeyCode::KeyO, "O"),
    (KeyCode::KeyP, "P"),
    (KeyCode::KeyQ, "Q"),
    (KeyCode::KeyR, "R"),
    (KeyCode::KeyS, "S"),
    (KeyCode::KeyT, "T"),
    (KeyCode::KeyU, "U"),
    (KeyCode::KeyV, "V"),
    (KeyCode::KeyW, "W"),
    (KeyCode::KeyX, "X"),
    (KeyCode::KeyY, "Y"),
    (KeyCode::KeyZ, "Z"),
    (KeyCode::F1, "F1"),
    (KeyCode::F2, "F2"),
    (KeyCode::F3, "F3"),
    (KeyCode::F4, "F4"),
    (KeyCode::F5, "F5"),
    (KeyCode::F6, "F6"),
];

/// A key or mouse button whose `[Engine.Input]` binding can name buttons.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BoundInput {
    Key(KeyCode),
    Mouse(MouseButton),
}

/// `EInputKey` names of the mouse buttons. `UInput` executes their bindings
/// like any key's: HP2 binds `LeftMouse=AltFire | Button bBroomAction |
/// Button bVendorReply`, and the trade box reads `bVendorReply`.
const MOUSE_BUTTONS: [(MouseButton, &str); 3] = [
    (MouseButton::Left, "LeftMouse"),
    (MouseButton::Right, "RightMouse"),
    (MouseButton::Middle, "MiddleMouse"),
];

/// The `Button` commands bound to keys and mouse buttons. `UInput` sets a
/// button's byte while an input that names it, directly or through an alias,
/// is held.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct KeyButtons {
    keys: Vec<(BoundInput, Vec<String>)>,
    names: Vec<String>,
}

impl KeyButtons {
    pub(super) fn from_config(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let aliases = (0..ALIAS_COUNT)
            .filter_map(|index| lookup(&format!("Aliases[{index}]")))
            .filter_map(|value| parse_alias(&value))
            .collect::<Vec<_>>();
        let keys = KEYBOARD_KEYS
            .iter()
            .map(|&(key, name)| (BoundInput::Key(key), name))
            .chain(
                MOUSE_BUTTONS
                    .iter()
                    .map(|&(button, name)| (BoundInput::Mouse(button), name)),
            )
            .filter_map(|(input, name)| {
                let buttons = binding_buttons(&lookup(name)?, &aliases);
                (!buttons.is_empty()).then_some((input, buttons))
            })
            .collect::<Vec<_>>();
        let mut names = Vec::<String>::new();
        for name in keys.iter().flat_map(|(_, buttons)| buttons) {
            if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                names.push(name.clone());
            }
        }
        Self { keys, names }
    }

    /// Every bound button with whether a held key sets it.
    pub(super) fn held(&self, held: impl Fn(BoundInput) -> bool) -> Vec<(String, bool)> {
        self.names
            .iter()
            .map(|name| {
                let down = self.keys.iter().any(|(key, buttons)| {
                    held(*key)
                        && buttons
                            .iter()
                            .any(|button| button.eq_ignore_ascii_case(name))
                });
                (name.clone(), down)
            })
            .collect()
    }
}

/// The buttons a binding names, directly or through the first alias of a
/// command's name.
fn binding_buttons(binding: &str, aliases: &[(String, String)]) -> Vec<String> {
    let mut buttons = Vec::new();
    for command in binding.split('|').map(str::trim) {
        if let Some(button) = button_command(command) {
            buttons.push(button);
            continue;
        }
        let name = command.split_whitespace().next().unwrap_or_default();
        if let Some((_, aliased)) = aliases
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(name))
        {
            buttons.extend(aliased.split('|').map(str::trim).filter_map(button_command));
        }
    }
    buttons
}

/// Parses `Button <name>`.
fn button_command(command: &str) -> Option<String> {
    let mut words = command.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("Button") {
        return None;
    }
    words.next().map(str::to_owned)
}

/// Parses `(Command="...",Alias=Name)`.
fn parse_alias(value: &str) -> Option<(String, String)> {
    let command_start = value.find("Command=\"")? + "Command=\"".len();
    let command_end = command_start + value[command_start..].find('"')?;
    let command = value[command_start..command_end].to_owned();
    let alias_start = value.find("Alias=")? + "Alias=".len();
    let alias = value[alias_start..]
        .trim_end_matches(')')
        .split([',', ')'])
        .next()?
        .trim()
        .to_owned();
    (!alias.is_empty() && !alias.eq_ignore_ascii_case("None")).then_some((alias, command))
}

/// Executes a binding's `|`-separated commands. An alias name runs the first
/// alias with that name, as `UInput::Exec` does.
fn binding_axes(binding: &str, aliases: &[(String, String)]) -> MovementAxes {
    let mut total = MovementAxes::default();
    for command in binding.split('|').map(str::trim) {
        if let Some(axes) = axis_command(command) {
            total.add(axes);
            continue;
        }
        let name = command.split_whitespace().next().unwrap_or_default();
        if let Some((_, aliased)) = aliases
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(name))
        {
            for command in aliased.split('|').map(str::trim) {
                if let Some(axes) = axis_command(command) {
                    total.add(axes);
                }
            }
        }
    }
    total
}

/// Parses `Axis <name> Speed=<value>`; `Speed` defaults to 1.
fn axis_command(command: &str) -> Option<MovementAxes> {
    let mut words = command.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("Axis") {
        return None;
    }
    let axis = words.next()?;
    let speed = words
        .find_map(|word| {
            word.split_once('=')
                .filter(|(key, _)| key.eq_ignore_ascii_case("Speed"))
                .map(|(_, value)| value.parse::<f32>().ok())
        })
        .unwrap_or(Some(1.0))?;
    Some(match axis.to_ascii_lowercase().as_str() {
        "abasex" => axes(speed, 0.0, 0.0),
        "abasey" => axes(0.0, speed, 0.0),
        "astrafe" => axes(0.0, 0.0, speed),
        _ => MovementAxes::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let entries = entries
            .iter()
            .map(|(key, value)| (key.to_ascii_lowercase(), (*value).to_owned()))
            .collect::<Vec<_>>();
        move |key| {
            entries
                .iter()
                .find(|(candidate, _)| *candidate == key.to_ascii_lowercase())
                .map(|(_, value)| value.clone())
        }
    }

    const ALIASES: [(&str, &str); 6] = [
        (
            "Aliases[2]",
            "(Command=\"Axis aBaseY  Speed=+300.0\",Alias=MoveForward)",
        ),
        (
            "Aliases[3]",
            "(Command=\"Axis aBaseY  Speed=-300.0\",Alias=MoveBackward)",
        ),
        (
            "Aliases[4]",
            "(Command=\"Axis aBaseX Speed=-200.0\",Alias=RotLeft)",
        ),
        (
            "Aliases[6]",
            "(Command=\"Axis aStrafe Speed=-300.0\",Alias=StrafeLeft)",
        ),
        (
            "Aliases[7]",
            "(Command=\"Axis aStrafe Speed=+300.0\",Alias=StrafeRight)",
        ),
        (
            "Aliases[25]",
            "(Command=\"Axis aForward  Speed=+300.0\",Alias=MoveForward)",
        ),
    ];

    #[test]
    fn held_keys_set_their_buttons_directly_and_through_aliases() {
        let entries = [
            (
                "Aliases[8]",
                "(Command=\"Jump | Button bSpellBallAction\",Alias=Jump)",
            ),
            ("Enter", "button bSkipCutScene"),
            ("Ctrl", "Jump | Button bBroomAction"),
            ("Q", "Button bDrinkWiggenwell"),
            (
                "LeftMouse",
                "AltFire | Button bBroomAction | Button bVendorReply",
            ),
        ];
        let buttons = KeyButtons::from_config(config(&entries));
        let held = buttons.held(|input| {
            input == BoundInput::Key(KeyCode::Enter)
                || input == BoundInput::Key(KeyCode::ControlRight)
        });
        assert_eq!(
            held,
            [
                ("bSkipCutScene".to_owned(), true),
                ("bSpellBallAction".to_owned(), true),
                ("bBroomAction".to_owned(), true),
                ("bDrinkWiggenwell".to_owned(), false),
                ("bVendorReply".to_owned(), false),
            ]
        );
        let clicked = buttons.held(|input| input == BoundInput::Mouse(MouseButton::Left));
        assert!(clicked.contains(&("bVendorReply".to_owned(), true)));
        assert!(clicked.contains(&("bBroomAction".to_owned(), true)));
    }

    #[test]
    fn letter_keys_follow_their_own_strafe_bindings() {
        let mut entries = ALIASES.to_vec();
        entries.extend([
            ("W", "MoveForward"),
            ("S", "MoveBackward"),
            ("A", "StrafeLeft"),
            ("D", "StrafeRight"),
            ("Left", "RotLeft | Button bBroomYawLeft"),
        ]);
        let axes = KeyAxes::from_config(config(&entries));
        let held = |keys: &[KeyCode]| axes.held(|key| keys.contains(&key));
        assert_eq!(held(&[KeyCode::KeyA]), axes_of(0.0, 0.0, -6_000.0));
        assert_eq!(held(&[KeyCode::KeyD]), axes_of(0.0, 0.0, 6_000.0));
        assert_eq!(held(&[KeyCode::KeyW]), axes_of(0.0, 6_000.0, 0.0));
        assert_eq!(held(&[KeyCode::KeyS]), axes_of(0.0, -6_000.0, 0.0));
        assert_eq!(held(&[KeyCode::ArrowLeft]), axes_of(-4_000.0, 0.0, 0.0));
    }

    #[test]
    fn unbound_letter_keys_copy_their_arrow_key() {
        let entries = [
            (
                "Aliases[4]",
                "(Command=\"Axis aBaseX Speed=-150.0\",Alias=RotLeft)",
            ),
            (
                "Aliases[6]",
                "(Command=\"Axis aStrafe Speed=-300.0\",Alias=StrafeLeft)",
            ),
            ("Left", "RotLeft | StrafeLeft | Button bBroomYawLeft"),
            ("A", "Button bBroomBoost"),
        ];
        let axes = KeyAxes::from_config(config(&entries));
        let left = axes_of(-3_000.0, 0.0, -6_000.0);
        assert_eq!(axes.held(|key| key == KeyCode::ArrowLeft), left);
        assert_eq!(axes.held(|key| key == KeyCode::KeyA), left);
        assert_eq!(KeyAxes::default().held(|key| key == KeyCode::KeyA), left);
    }

    fn axes_of(base_x: f32, base_y: f32, strafe: f32) -> MovementAxes {
        MovementAxes {
            base_x,
            base_y,
            strafe,
        }
    }
}
