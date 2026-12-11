/// Raw keyboard packets use generic VK_SHIFT/VK_CONTROL/VK_MENU. Resolve
/// left/right using make code and E0; extended navigation is not numpad.
pub fn key_from_raw(vkey: u16, make_code: u16, extended: bool) -> rdev::Key {
    let vk = match vkey {
        0x10 => {
            if make_code == 0x36 {
                0xa1
            } else {
                0xa0
            }
        }
        0x11 => {
            if extended {
                0xa3
            } else {
                0xa2
            }
        }
        0x12 => {
            if extended {
                0xa5
            } else {
                0xa4
            }
        }
        _ => vkey,
    };
    if !extended {
        match vk {
            0x2d => return rdev::Key::Kp0,
            0x23 => return rdev::Key::Kp1,
            0x28 => return rdev::Key::Kp2,
            0x22 => return rdev::Key::Kp3,
            0x25 => return rdev::Key::Kp4,
            0x0c => return rdev::Key::Kp5,
            0x27 => return rdev::Key::Kp6,
            0x24 => return rdev::Key::Kp7,
            0x26 => return rdev::Key::Kp8,
            0x21 => return rdev::Key::Kp9,
            0x2e => return rdev::Key::KpDelete,
            _ => {}
        }
    }
    vk_to_key_with_ext(u32::from(vk), extended)
}

pub fn vk_to_key_with_ext(vk: u32, extended: bool) -> rdev::Key {
    use rdev::Key;
    match vk {
        0x0D if extended => Key::KpReturn,
        _ => key_from_code(vk as u16),
    }
}

pub fn key_from_code(code: u16) -> rdev::Key {
    match code {
        164 => rdev::Key::Alt,
        165 => rdev::Key::AltGr,
        0x08 => rdev::Key::Backspace,
        20 => rdev::Key::CapsLock,
        162 => rdev::Key::ControlLeft,
        163 => rdev::Key::ControlRight,
        46 => rdev::Key::Delete,
        40 => rdev::Key::DownArrow,
        35 => rdev::Key::End,
        27 => rdev::Key::Escape,
        112 => rdev::Key::F1,
        113 => rdev::Key::F2,
        114 => rdev::Key::F3,
        115 => rdev::Key::F4,
        116 => rdev::Key::F5,
        117 => rdev::Key::F6,
        118 => rdev::Key::F7,
        119 => rdev::Key::F8,
        120 => rdev::Key::F9,
        121 => rdev::Key::F10,
        122 => rdev::Key::F11,
        123 => rdev::Key::F12,
        36 => rdev::Key::Home,
        45 => rdev::Key::Insert,
        37 => rdev::Key::LeftArrow,
        91 => rdev::Key::MetaLeft,
        92 => rdev::Key::MetaRight,
        144 => rdev::Key::NumLock,
        34 => rdev::Key::PageDown,
        33 => rdev::Key::PageUp,
        19 => rdev::Key::Pause,
        44 => rdev::Key::PrintScreen,
        0x0D => rdev::Key::Return,
        39 => rdev::Key::RightArrow,
        145 => rdev::Key::ScrollLock,
        160 => rdev::Key::ShiftLeft,
        161 => rdev::Key::ShiftRight,
        32 => rdev::Key::Space,
        0x09 => rdev::Key::Tab,
        38 => rdev::Key::UpArrow,

        65 => rdev::Key::KeyA,
        66 => rdev::Key::KeyB,
        67 => rdev::Key::KeyC,
        68 => rdev::Key::KeyD,
        69 => rdev::Key::KeyE,
        70 => rdev::Key::KeyF,
        71 => rdev::Key::KeyG,
        72 => rdev::Key::KeyH,
        73 => rdev::Key::KeyI,
        74 => rdev::Key::KeyJ,
        75 => rdev::Key::KeyK,
        76 => rdev::Key::KeyL,
        77 => rdev::Key::KeyM,
        78 => rdev::Key::KeyN,
        79 => rdev::Key::KeyO,
        80 => rdev::Key::KeyP,
        81 => rdev::Key::KeyQ,
        82 => rdev::Key::KeyR,
        83 => rdev::Key::KeyS,
        84 => rdev::Key::KeyT,
        85 => rdev::Key::KeyU,
        86 => rdev::Key::KeyV,
        87 => rdev::Key::KeyW,
        88 => rdev::Key::KeyX,
        89 => rdev::Key::KeyY,
        90 => rdev::Key::KeyZ,

        49 => rdev::Key::Num1,
        50 => rdev::Key::Num2,
        51 => rdev::Key::Num3,
        52 => rdev::Key::Num4,
        53 => rdev::Key::Num5,
        54 => rdev::Key::Num6,
        55 => rdev::Key::Num7,
        56 => rdev::Key::Num8,
        57 => rdev::Key::Num9,
        48 => rdev::Key::Num0,

        192 => rdev::Key::BackQuote,
        189 => rdev::Key::Minus,
        187 => rdev::Key::Equal,
        219 => rdev::Key::LeftBracket,
        221 => rdev::Key::RightBracket,
        186 => rdev::Key::SemiColon,
        222 => rdev::Key::Quote,
        220 => rdev::Key::BackSlash,
        226 => rdev::Key::IntlBackslash,
        188 => rdev::Key::Comma,
        190 => rdev::Key::Dot,
        191 => rdev::Key::Slash,

        109 => rdev::Key::KpMinus,
        107 => rdev::Key::KpPlus,
        106 => rdev::Key::KpMultiply,
        111 => rdev::Key::KpDivide,
        96 => rdev::Key::Kp0,
        97 => rdev::Key::Kp1,
        98 => rdev::Key::Kp2,
        99 => rdev::Key::Kp3,
        100 => rdev::Key::Kp4,
        101 => rdev::Key::Kp5,
        102 => rdev::Key::Kp6,
        103 => rdev::Key::Kp7,
        104 => rdev::Key::Kp8,
        105 => rdev::Key::Kp9,
        110 => rdev::Key::KpDelete,

        _ => rdev::Key::Unknown(code.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowdesk_common::maps;
    #[test]
    fn raw_modifiers_numpad_and_menu_are_distinct() {
        for (vk, scan, ext, label) in [
            (0x10, 0x2a, false, "shift_l"),
            (0x10, 0x36, false, "shift_r"),
            (0x11, 0x1d, true, "ctrl_r"),
            (0x11, 0x1d, false, "ctrl_l"),
            (0x12, 0x38, true, "alt_r"),
            (0x12, 0x38, false, "alt_l"),
            (0x0d, 0x1c, true, "numpad_enter"),
            (0x0d, 0x1c, false, "enter"),
            (0x24, 0x47, false, "numpad7"),
            (0x24, 0x47, true, "home"),
            (93, 0x5d, true, "menu"),
        ] {
            assert_eq!(
                maps::key_to_string(&key_from_raw(vk, scan, ext)).unwrap(),
                label
            );
        }
    }
}
