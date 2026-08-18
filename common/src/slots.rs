//! Global mapping table between input-event *labels* (the application-level
//! `HashMap<String, u64>` representation) and their persistent storage
//! **column names**.
//!
//! This module is the single source of truth for the wide-table layout. Both
//! backends (SQLite, MongoDB plaintext) translate labels <-> columns ONLY
//! through [`label_to_column`] / [`column_to_label`], so the external API
//! (which only ever sees string labels) is unaffected by the internal storage
//! shape.
//!
//! # Layout
//!
//! Keyboard and mouse use **separate enum spaces** and never collide:
//!
//! | space  | columns                | labels                                        |
//! |--------|------------------------|-----------------------------------------------|
//! | keyboard (`c`) | `c1..=c106` | the fixed named keys ([`KEY_LABELS`]) |
//! | keyboard (`c`) | `c111..=c1134` | `unknown_{vk}` dynamic keys (vk % 1024) |
//! | keyboard (`c`) | `c1651..=c1657` | media keys |
//! | mouse (`m`)   | `m1..=m9`   | named buttons + scroll directions ([`MOUSE_LABELS`]) |
//! | mouse (`m`)   | `m1000..=m1511` | `m_unknown_{n}` dynamic buttons (n % 512) |
//!
//! The keyboard `c` numbers deliberately match the *historical* columns that
//! predate the split, so keyboard data in existing databases needs no
//! migration.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Number of statically-known keyboard keys.
pub const KEY_MAX: u32 = 106;
/// Stable labels for the fixed keyboard keys. `KEY_LABELS[i]` maps to column
/// `c{i + 1}`. MUST stay in sync with `keymouse_common::maps::key_to_string`.
pub const KEY_LABELS: &[&str] = &[
    // group 1: special / modifier / navigation / function keys (40)
    "alt_l", "alt_r", "backspace", "caps_lock", "ctrl_l", "ctrl_r", "delete", "down",
    "end", "esc", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10",
    "f11", "f12", "home", "insert", "left", "meta", "meta_r", "numpad_lock",
    "page_down", "page_up", "pause", "print_screen", "enter", "right", "scroll_lock",
    "shift_l", "shift_r", "space", "tab", "up",
    // group 2: letters a..z (26)
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
    "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
    // group 3: digits 0..9 (10)
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
    // group 4: symbol keys (12)
    "`", "-", "=", "[", "]", ";", "'", "backslash", "intl_backslash", ",", ".", "/",
    // group 5: numpad digits (10)
    "numpad0", "numpad1", "numpad2", "numpad3", "numpad4", "numpad5", "numpad6",
    "numpad7", "numpad8", "numpad9",
    // group 6: numpad operations (6)
    "numpad_enter", "numpad_subtract", "numpad_add", "numpad_multiply",
    "numpad_divide", "numpad_decimal",
    // group 7: fn (1)
    "fn",
    // group 8: system keys that rdev reports as Unknown with a stable vk (1)
    "menu",
];

/// Base column number for `unknown_{vk}` dynamic keys. Kept at its historical
/// value (111) so pre-existing keyboard columns (`c111..`) need no migration;
/// columns `c107..=c110` (the legacy mouse-button block) are deliberately left
/// unused in the new layout.
pub const KEY_UNKNOWN_BASE: u32 = 111;
/// Size of the reserved `unknown_{vk}` block. The vk is taken modulo this, so
/// the block is fully reversible for the normal (small) vk range and bounded
/// in size (worst case ~`KEY_UNKNOWN_BASE + KEY_UNKNOWN_BLOCK` columns).
pub const KEY_UNKNOWN_BLOCK: u32 = 1024;

/// Base column number for the fixed media-key block. Kept at its historical
/// value so pre-existing `c1651..` columns need no migration.
pub const KEY_MEDIA_BASE: u32 = 1651;
/// The fixed media-key labels, in column order. Only a subset was ever stored
/// by the legacy build (`media_volume_up` / `media_volume_down`); the rest are
/// reserved so the block stays contiguous and self-documenting.
pub const KEY_MEDIA_LABELS: &[&str] = &[
    "media_volume_up",
    "media_volume_down",
    "media_volume_mute",
    "media_play_pause",
    "media_stop",
    "media_next_track",
    "media_prev_track",
];

/// Number of statically-known mouse labels (buttons + scroll directions).
pub const MOUSE_MAX: u32 = 9;
/// Stable labels for the fixed mouse entries. `MOUSE_LABELS[i]` maps to column
/// `m{i + 1}`. MUST stay in sync with `keymouse_common::maps::button_to_string`
/// and the scroll labels emitted by `keymouse_monitor::listener::common`.
pub const MOUSE_LABELS: &[&str] = &[
    "m_left", "m_right", "m_middle", "m_x1", "m_x2",
    "m_scroll_up", "m_scroll_down", "m_scroll_right", "m_scroll_left",
];

/// The five named mouse buttons, in column order (`m1..=m5`).
pub const MOUSE_BUTTON_LABELS: &[&str] = &["m_left", "m_right", "m_middle", "m_x1", "m_x2"];
/// The four scroll-direction labels, in column order (`m6..=m9`).
pub const MOUSE_SCROLL_LABELS: &[&str] =
    &["m_scroll_up", "m_scroll_down", "m_scroll_right", "m_scroll_left"];

/// Base column number for `m_unknown_{n}` dynamic buttons.
pub const MOUSE_UNKNOWN_BASE: u32 = 1000;
/// Size of the reserved `m_unknown_{n}` block.
pub const MOUSE_UNKNOWN_BLOCK: u32 = 512;

// Compile-time guards: the label arrays must contain exactly the declared
// number of entries. If these fail to compile, the arrays are miscounted.
const _: () = assert!(KEY_LABELS.len() == KEY_MAX as usize);
const _: () = assert!(MOUSE_LABELS.len() == MOUSE_MAX as usize);
const _: () = assert!(MOUSE_BUTTON_LABELS.len() == 5);
const _: () = assert!(MOUSE_SCROLL_LABELS.len() == 4);

struct Maps {
    label_to_col: HashMap<&'static str, &'static str>,
    col_to_label: HashMap<&'static str, &'static str>,
}

static MAPS: OnceLock<Maps> = OnceLock::new();

fn col_static(prefix: &str, n: u32) -> &'static str {
    Box::leak(format!("{prefix}{n}").into_boxed_str())
}

/// The single global mapping table. Built once from the label arrays; both
/// directions are derived from the same data, so they can never drift apart.
fn maps() -> &'static Maps {
    MAPS.get_or_init(|| {
        let mut label_to_col = HashMap::new();
        let mut col_to_label = HashMap::new();
        for (i, label) in KEY_LABELS.iter().enumerate() {
            let col = col_static("c", (i as u32) + 1);
            label_to_col.insert(*label, col);
            col_to_label.insert(col, *label);
        }
        for (i, label) in MOUSE_LABELS.iter().enumerate() {
            let col = col_static("m", (i as u32) + 1);
            label_to_col.insert(*label, col);
            col_to_label.insert(col, *label);
        }
        for (i, label) in KEY_MEDIA_LABELS.iter().enumerate() {
            let col = col_static("c", KEY_MEDIA_BASE + (i as u32));
            label_to_col.insert(*label, col);
            col_to_label.insert(col, *label);
        }
        Maps { label_to_col, col_to_label }
    })
}

fn split_col(col: &str) -> Option<(char, u32)> {
    let mut chars = col.chars();
    let p = chars.next()?;
    if p != 'c' && p != 'm' {
        return None;
    }
    let num: u32 = col[1..].parse().ok()?;
    Some((p, num))
}

/// Map a key/mouse label to its storage column name, or `None` if the label is
/// not representable (should not happen for labels produced by `maps`).
///
/// * Named keyboard keys resolve to `c1..=c106`.
/// * Named mouse buttons / scroll resolve to `m1..=m9`.
/// * Media keys resolve to `c1651..=c1657`.
/// * `unknown_{vk}` resolves to `c{111 + (vk % 1024)}`.
/// * `m_unknown_{n}` resolves to `m{1000 + (n % 512)}`.
pub fn label_to_column(label: &str) -> Option<Cow<'static, str>> {
    // Historical aliases used by older builds / exports. Accept them and
    // resolve through the current label so imported data is not dropped.
    if let Some(rest) = label.strip_prefix("mouse_") {
        return label_to_column(&format!("m_{rest}"));
    }
    if label == "cmd_r" {
        return label_to_column("meta_r");
    }
    if label == "media_next" {
        return label_to_column("media_next_track");
    }
    if label == "scroll_left_dir" {
        return label_to_column("m_scroll_left");
    }
    if label == "scroll_right_dir" {
        return label_to_column("m_scroll_right");
    }
    if let Some(&col) = maps().label_to_col.get(label) {
        return Some(Cow::Borrowed(col));
    }
    if let Some(rest) = label.strip_prefix("unknown_") {
        if let Ok(vk) = rest.parse::<u32>() {
            return Some(Cow::Owned(format!(
                "c{}",
                KEY_UNKNOWN_BASE + (vk % KEY_UNKNOWN_BLOCK)
            )));
        }
        return None;
    }
    if let Some(rest) = label.strip_prefix("m_unknown_") {
        if let Ok(n) = rest.parse::<u32>() {
            return Some(Cow::Owned(format!(
                "m{}",
                MOUSE_UNKNOWN_BASE + (n % MOUSE_UNKNOWN_BLOCK)
            )));
        }
        return None;
    }
    None
}

/// Inverse of [`label_to_column`]. Returns the label for a column name, or
/// `None` if the column is not a valid data column.
///
/// For the reserved unknown blocks the original `vk`/`n` is recovered from the
/// column number (exact for values below the block size, which covers every
/// real virtual-key code rdev emits on Windows).
pub fn column_to_label(col: &str) -> Option<String> {
    if let Some(&label) = maps().col_to_label.get(col) {
        return Some(label.to_string());
    }
    let (prefix, num) = split_col(col)?;
    match prefix {
        'c' if num >= KEY_UNKNOWN_BASE && num < KEY_UNKNOWN_BASE + KEY_UNKNOWN_BLOCK => {
            Some(format!("unknown_{}", num - KEY_UNKNOWN_BASE))
        }
        'm' if num >= MOUSE_UNKNOWN_BASE && num < MOUSE_UNKNOWN_BASE + MOUSE_UNKNOWN_BLOCK => {
            Some(format!("m_unknown_{}", num - MOUSE_UNKNOWN_BASE))
        }
        _ => None,
    }
}

/// True if `col` is a wide-table data column under the current layout
/// (`c{digits}` or `m{digits}`) that maps back to a known label. Used by the
/// backends to filter physical columns from schema introspection.
pub fn is_data_column(col: &str) -> bool {
    column_to_label(col).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_counts_match() {
        assert_eq!(KEY_LABELS.len(), KEY_MAX as usize);
        assert_eq!(MOUSE_LABELS.len(), MOUSE_MAX as usize);
        assert_eq!(MOUSE_BUTTON_LABELS.len(), 5);
        assert_eq!(MOUSE_SCROLL_LABELS.len(), 4);
    }

    #[test]
    fn known_labels_roundtrip() {
        for label in KEY_LABELS.iter().chain(MOUSE_LABELS.iter()).chain(KEY_MEDIA_LABELS.iter()) {
            let col = label_to_column(label).expect("label maps");
            assert_eq!(column_to_label(&col).as_deref(), Some(*label), "col {col}");
        }
    }

    #[test]
    fn keyboard_columns_are_c_prefixed() {
        for label in KEY_LABELS {
            let col = label_to_column(label).unwrap();
            assert!(col.starts_with('c'), "{label} -> {col}");
        }
        for label in KEY_MEDIA_LABELS {
            let col = label_to_column(label).unwrap();
            assert!(col.starts_with('c'), "{label} -> {col}");
        }
    }

    #[test]
    fn mouse_columns_are_m_prefixed() {
        for label in MOUSE_LABELS {
            let col = label_to_column(label).unwrap();
            assert!(col.starts_with('m'), "{label} -> {col}");
        }
    }

    #[test]
    fn keyboard_and_mouse_spaces_are_separate() {
        // No column name collision between the two enum spaces, and the same
        // number means different things in each space.
        let keyboard: std::collections::HashSet<String> = KEY_LABELS
            .iter()
            .chain(KEY_MEDIA_LABELS.iter())
            .map(|l| label_to_column(l).unwrap().into_owned())
            .collect();
        let mouse: std::collections::HashSet<String> = MOUSE_LABELS
            .iter()
            .map(|l| label_to_column(l).unwrap().into_owned())
            .collect();
        assert!(keyboard.iter().all(|c| c.starts_with('c')));
        assert!(mouse.iter().all(|c| c.starts_with('m')));
        assert!(keyboard.is_disjoint(&mouse));
        // m1..m9 must never overlap the unknown-mouse block.
        assert!(MOUSE_MAX < MOUSE_UNKNOWN_BASE);
    }

    #[test]
    fn keyboard_numbering_is_stable() {
        assert_eq!(label_to_column("alt_l").as_deref(), Some("c1"));
        assert_eq!(label_to_column("a").as_deref(), Some("c41"));
        assert_eq!(label_to_column("m").as_deref(), Some("c53"));
        assert_eq!(label_to_column("z").as_deref(), Some("c66"));
        assert_eq!(label_to_column("numpad0").as_deref(), Some("c89"));
        assert_eq!(label_to_column("fn").as_deref(), Some("c105"));
    }

    #[test]
    fn mouse_numbering_is_independent() {
        assert_eq!(label_to_column("m_left").as_deref(), Some("m1"));
        assert_eq!(label_to_column("m_right").as_deref(), Some("m2"));
        assert_eq!(label_to_column("m_middle").as_deref(), Some("m3"));
        assert_eq!(label_to_column("m_x1").as_deref(), Some("m4"));
        assert_eq!(label_to_column("m_x2").as_deref(), Some("m5"));
        assert_eq!(label_to_column("m_scroll_up").as_deref(), Some("m6"));
        assert_eq!(label_to_column("m_scroll_down").as_deref(), Some("m7"));
        assert_eq!(label_to_column("m_scroll_right").as_deref(), Some("m8"));
        assert_eq!(label_to_column("m_scroll_left").as_deref(), Some("m9"));
    }

    #[test]
    fn media_labels_map_and_roundtrip() {
        for (i, label) in KEY_MEDIA_LABELS.iter().enumerate() {
            let col = label_to_column(label).unwrap();
            assert_eq!(col, format!("c{}", KEY_MEDIA_BASE + i as u32));
            assert_eq!(column_to_label(&col).as_deref(), Some(*label));
        }
    }

    #[test]
    fn unknown_keys_deterministic_and_reversible() {
        for vk in [0u32, 1, 65, 255, 1023] {
            let label = format!("unknown_{vk}");
            let col = label_to_column(&label).unwrap();
            assert!(col.starts_with('c'));
            let num = col[1..].parse::<u32>().unwrap();
            assert!(num >= KEY_UNKNOWN_BASE && num < KEY_UNKNOWN_BASE + KEY_UNKNOWN_BLOCK);
            assert_eq!(column_to_label(&col).unwrap(), label);
        }
    }

    #[test]
    fn mouse_unknown_deterministic_and_reversible() {
        for n in [1u32, 3, 99, 511] {
            let label = format!("m_unknown_{n}");
            let col = label_to_column(&label).unwrap();
            assert!(col.starts_with('m'));
            let num = col[1..].parse::<u32>().unwrap();
            assert!(num >= MOUSE_UNKNOWN_BASE && num < MOUSE_UNKNOWN_BASE + MOUSE_UNKNOWN_BLOCK);
            assert_eq!(column_to_label(&col).unwrap(), label);
        }
    }

    #[test]
    fn unknown_keyboard_does_not_collide_with_media() {
        // The dynamic unknown-key block must end before the media block.
        assert!(KEY_UNKNOWN_BASE + KEY_UNKNOWN_BLOCK <= KEY_MEDIA_BASE);
    }

    #[test]
    fn unmapped_label_is_none() {
        assert_eq!(label_to_column("totally_made_up"), None);
        assert_eq!(column_to_label("nope"), None);
        assert_eq!(column_to_label("c107"), None, "unused legacy gap does not map");
        assert_eq!(column_to_label("c110"), None);
    }

    #[test]
    fn legacy_mouse_prefix_aliases_to_m_prefix() {
        assert_eq!(label_to_column("mouse_left"), label_to_column("m_left"));
        assert_eq!(label_to_column("mouse_scroll_up"), label_to_column("m_scroll_up"));
        assert_eq!(label_to_column("mouse_unknown_3"), label_to_column("m_unknown_3"));
    }

    #[test]
    fn legacy_cmd_r_aliases_to_meta_r() {
        assert_eq!(label_to_column("cmd_r"), label_to_column("meta_r"));
    }

    #[test]
    fn menu_is_a_static_keyboard_key() {
        assert_eq!(label_to_column("menu").as_deref(), Some("c106"));
        assert_eq!(column_to_label("c106").as_deref(), Some("menu"));
    }

    #[test]
    fn legacy_media_next_aliases_to_media_next_track() {
        assert_eq!(label_to_column("media_next"), label_to_column("media_next_track"));
        assert_eq!(label_to_column("media_next").as_deref(), Some("c1656"));
    }

    #[test]
    fn legacy_scroll_dir_labels_alias_to_m_scroll() {
        assert_eq!(label_to_column("scroll_left_dir"), label_to_column("m_scroll_left"));
        assert_eq!(label_to_column("scroll_right_dir"), label_to_column("m_scroll_right"));
        assert_eq!(label_to_column("scroll_left_dir").as_deref(), Some("m9"));
        assert_eq!(label_to_column("scroll_right_dir").as_deref(), Some("m8"));
    }

    #[test]
    fn all_export_file_labels_resolve() {
        // Every unique label in keymonitor-export-2026-08-17.json must map to a
        // column, otherwise importing that file silently drops data.
        let labels = [
            "'", "-", ",", ".", "/", ";", "[", "]", "`", "=",
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
            "a", "alt_l", "alt_r", "b", "backslash", "backspace", "c", "caps_lock",
            "cmd_r", "ctrl_l", "ctrl_r", "d", "delete", "down", "e", "end", "enter",
            "esc", "f", "f1", "f10", "f11", "f12", "f2", "f3", "f4", "f5", "f6",
            "f7", "f8", "f9", "g", "h", "home", "i", "insert", "j", "k", "l",
            "left", "m", "media_next", "media_play_pause", "media_stop",
            "media_volume_down", "media_volume_mute", "media_volume_up", "menu",
            "meta", "meta_r", "mouse_left", "mouse_middle", "mouse_right",
            "mouse_scroll_down", "mouse_scroll_up", "mouse_unknown_0", "mouse_x1",
            "mouse_x2", "n", "numpad_add", "numpad_decimal", "numpad_divide",
            "numpad_enter", "numpad_lock", "numpad_multiply", "numpad_subtract",
            "numpad0", "numpad1", "numpad2", "numpad3", "numpad4", "numpad5",
            "numpad6", "numpad7", "numpad8", "numpad9", "o", "p", "page_down",
            "page_up", "pause", "print_screen", "q", "r", "right", "s",
            "scroll_left_dir", "scroll_lock", "scroll_right_dir", "shift_l",
            "shift_r", "space", "t", "tab", "u", "up", "v", "w", "x", "y", "z",
        ];
        for label in labels {
            assert!(
                label_to_column(label).is_some(),
                "export label '{label}' must resolve to a column"
            );
        }
    }

    #[test]
    fn scroll_labels_sit_in_mouse_space() {
        assert_eq!(label_to_column("m_scroll_up").as_deref(), Some("m6"));
        assert_eq!(label_to_column("m_scroll_left").as_deref(), Some("m9"));
    }
}
