//! Mapping between key/mouse *labels* (the application-level
//! `HashMap<String, u64>` representation) and stable integer *slot* numbers
//! used as wide-table column names (`c1`, `c2`, ...).
//!
//! This module is the single source of truth for the wide-table layout. Both
//! backends (SQLite, MongoDB plaintext) translate labels <-> slots through it,
//! so the external API (which only ever sees string labels) is unaffected by
//! the internal storage shape.
//!
//! Slot layout:
//! - `1..=STATIC_MAX`        : the fixed set of named keys / mouse buttons
//!                             (see [`STATIC_LABELS`]).
//! - `UNKNOWN_BASE..`        : `unknown_{vk}` dynamic keys. Deterministic and
//!                             reversible for the normal (small) vk range.
//! - `MOUSE_UNKNOWN_BASE..`  : `m_unknown_{n}` dynamic buttons. Deterministic
//!                             and reversible for the normal (small) `n` range.
//!
//! Dynamic (`unknown_` / `m_unknown_`) keys each get their OWN column
//! (never merged into a single "Other" bucket) — this is the user-selected
//! option C. The reserved blocks are bounded, so the worst-case column count
//! stays well within any sane SQLite limit.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Number of statically-known slots (named keys + named mouse buttons).
pub const STATIC_MAX: u32 = 110;

/// Base slot for `unknown_{vk}` dynamic keys.
pub const UNKNOWN_BASE: u32 = STATIC_MAX + 1; // 111
/// Size of the reserved `unknown_{vk}` block. The vk is taken modulo this, so
/// the block is fully reversible for the normal (small) vk range and bounded
/// in size (worst case ~`UNKNOWN_BASE + UNKNOWN_BLOCK` columns).
pub const UNKNOWN_BLOCK: u32 = 1024;

/// Base slot for `m_unknown_{n}` dynamic buttons.
pub const MOUSE_UNKNOWN_BASE: u32 = UNKNOWN_BASE + UNKNOWN_BLOCK; // 1135
/// Size of the reserved `m_unknown_{n}` block.
pub const MOUSE_UNKNOWN_BLOCK: u32 = 512;

/// Base slot for the fixed scroll-direction labels. Placed AFTER the
/// `m_unknown` block so adding them never shifts the `unknown_` /
/// `m_unknown_` slot ranges or any already-stored wide-table columns
/// (backward compatible for existing databases that already hold
/// `unknown_{vk}` / `m_unknown_{n}` data).
pub const SCROLL_BASE: u32 = MOUSE_UNKNOWN_BASE + MOUSE_UNKNOWN_BLOCK; // 1647
/// The four fixed scroll-direction labels, in slot order. These mirror the
/// labels emitted by the listener in `keymouse_monitor::listener::common`.
pub const SCROLL_LABELS: &[&str] = &[
    "m_scroll_up",
    "m_scroll_down",
    "m_scroll_right",
    "m_scroll_left",
];

/// Base slot for a reserved block of *media* keys (volume / play / track
/// control). Placed AFTER the scroll block so adding it never shifts any
/// already-stored `unknown_` / `m_unknown_` / scroll slot ranges or the
/// wide-table columns that back them (backward compatible for existing
/// databases). These labels were emitted by older listener builds and must
/// stay resolvable so legacy long/nested rows still migrate.
pub const MEDIA_BASE: u32 = SCROLL_BASE + SCROLL_LABELS.len() as u32; // 1651
/// The fixed media-key labels, in slot order. Only a subset was ever stored by
/// the legacy build (`media_volume_up` / `media_volume_down`); the rest are
/// reserved so the block stays contiguous and self-documenting.
pub const MEDIA_LABELS: &[&str] = &[
    "media_volume_up",
    "media_volume_down",
    "media_volume_mute",
    "media_play_pause",
    "media_stop",
    "media_next_track",
    "media_prev_track",
];

/// Stable label for each static slot. `STATIC_LABELS[i]` is the label for slot
/// `i + 1`. MUST stay in sync with `keymouse_common::maps` (the outputs of
/// `key_to_string` / `button_to_string`). The order follows `maps.rs` grouping
/// so slot numbers are stable and meaningful.
pub const STATIC_LABELS: &[&str] = &[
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
    // group 8: mouse buttons (5)
    "m_left", "m_right", "m_middle", "m_x1", "m_x2",
];

// Compile-time guard: the static label array must contain exactly STATIC_MAX
// entries. If this fails to compile, the array above is miscounted.
const _: () = assert!(STATIC_LABELS.len() == STATIC_MAX as usize);

static LABEL_TO_SLOT: OnceLock<HashMap<&'static str, u32>> = OnceLock::new();

fn build_label_map() -> &'static HashMap<&'static str, u32> {
    LABEL_TO_SLOT.get_or_init(|| {
        STATIC_LABELS
            .iter()
            .enumerate()
            .map(|(i, l)| (*l, (i as u32) + 1))
            .collect()
    })
}

/// Map a key/mouse label to its stable slot number, or `None` if the label is
/// not representable (should not happen for labels produced by `maps`).
///
/// * Named keys/mouse buttons resolve to their fixed slot (`1..=STATIC_MAX`).
/// * `unknown_{vk}` resolves to `UNKNOWN_BASE + (vk % UNKNOWN_BLOCK)`.
/// * `m_unknown_{n}` resolves to `MOUSE_UNKNOWN_BASE + (n % MOUSE_UNKNOWN_BLOCK)`.
pub fn label_to_slot(label: &str) -> Option<u32> {
    // Backward compatibility: legacy databases stored mouse labels with the
    // `mouse_` prefix (e.g. `mouse_left`, `mouse_scroll_up`, `mouse_unknown_3`).
    // Accept them and resolve through the current `m_` prefix so old long-table
    // rows still migrate and decode after the rename.
    if let Some(rest) = label.strip_prefix("mouse_") {
        return label_to_slot(&format!("m_{rest}"));
    }
    // Legacy alias: older listener builds named the right Meta/Win key
    // `cmd_r`; the current label is `meta_r`. Redirect so legacy rows still
    // migrate instead of being silently dropped.
    if label == "cmd_r" {
        return label_to_slot("meta_r");
    }
    if let Some(&slot) = build_label_map().get(label) {
        return Some(slot);
    }
    // Fixed scroll-direction labels. These live in their own reserved block
    // (after the `m_unknown` block) so they never collide with the static
    // or `unknown_` / `m_unknown_` slot numbers.
    if let Some(idx) = SCROLL_LABELS.iter().position(|l| *l == label) {
        return Some(SCROLL_BASE + idx as u32);
    }
    // Reserved media-key block (volume / play / track). Placed after the scroll
    // block so it never collides with `unknown_` / `m_unknown_` slots.
    if let Some(idx) = MEDIA_LABELS.iter().position(|l| *l == label) {
        return Some(MEDIA_BASE + idx as u32);
    }
    if let Some(rest) = label.strip_prefix("unknown_") {
        if let Ok(vk) = rest.parse::<u32>() {
            return Some(UNKNOWN_BASE + (vk % UNKNOWN_BLOCK));
        }
        return None;
    }
    if let Some(rest) = label.strip_prefix("m_unknown_") {
        if let Ok(n) = rest.parse::<u32>() {
            return Some(MOUSE_UNKNOWN_BASE + (n % MOUSE_UNKNOWN_BLOCK));
        }
        return None;
    }
    None
}

/// Inverse of [`label_to_slot`]. Returns the label for a slot, or `None`.
///
/// For the reserved unknown blocks the original `vk`/`n` is recovered from the
/// slot (this is exact for values below the block size, which covers every
/// real virtual-key code rdev emits on Windows).
pub fn slot_to_label(slot: u32) -> Option<String> {
    if slot == 0 {
        return None;
    }
    if let Some(label) = STATIC_LABELS.get((slot - 1) as usize) {
        return Some((*label).to_string());
    }
    if slot >= UNKNOWN_BASE && slot < UNKNOWN_BASE + UNKNOWN_BLOCK {
        return Some(format!("unknown_{}", slot - UNKNOWN_BASE));
    }
    if slot >= MOUSE_UNKNOWN_BASE && slot < MOUSE_UNKNOWN_BASE + MOUSE_UNKNOWN_BLOCK {
        return Some(format!("m_unknown_{}", slot - MOUSE_UNKNOWN_BASE));
    }
    if slot >= SCROLL_BASE && slot < SCROLL_BASE + SCROLL_LABELS.len() as u32 {
        return Some(SCROLL_LABELS[(slot - SCROLL_BASE) as usize].to_string());
    }
    if slot >= MEDIA_BASE && slot < MEDIA_BASE + MEDIA_LABELS.len() as u32 {
        return Some(MEDIA_LABELS[(slot - MEDIA_BASE) as usize].to_string());
    }
    None
}

/// SQLite column name for a slot (prefixed with `c` so it is always a valid
/// identifier, e.g. column for slot 7 is `c7`).
pub fn column_name(slot: u32) -> String {
    format!("c{slot}")
}

/// Iterate over all static `(slot, label)` pairs. Useful for seeding / known
/// column bookkeeping.
pub fn named_slots() -> impl Iterator<Item = (u32, &'static str)> {
    STATIC_LABELS
        .iter()
        .enumerate()
        .map(|(i, l)| ((i as u32) + 1, *l))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_label_count_matches() {
        assert_eq!(STATIC_LABELS.len(), STATIC_MAX as usize);
    }

    #[test]
    fn known_labels_roundtrip() {
        for (slot, label) in named_slots() {
            assert_eq!(label_to_slot(label), Some(slot), "label {label}");
            assert_eq!(slot_to_label(slot).as_deref(), Some(label), "slot {slot}");
        }
    }

    #[test]
    fn unknown_keys_deterministic_and_reversible() {
        for vk in [0u32, 1, 65, 255, 511, 1023] {
            let label = format!("unknown_{vk}");
            let slot = label_to_slot(&label).unwrap();
            assert!(slot >= UNKNOWN_BASE && slot < UNKNOWN_BASE + UNKNOWN_BLOCK);
            assert_eq!(slot_to_label(slot).unwrap(), label);
        }
    }

    #[test]
    fn mouse_unknown_deterministic_and_reversible() {
        for n in [1u32, 3, 99, 511] {
            let label = format!("m_unknown_{n}");
            let slot = label_to_slot(&label).unwrap();
            assert!(slot >= MOUSE_UNKNOWN_BASE && slot < MOUSE_UNKNOWN_BASE + MOUSE_UNKNOWN_BLOCK);
            assert_eq!(slot_to_label(slot).unwrap(), label);
        }
    }

    #[test]
    fn column_name_prefix() {
        assert_eq!(column_name(1), "c1");
        assert_eq!(column_name(110), "c110");
        assert_eq!(column_name(UNKNOWN_BASE), "c111");
        assert_eq!(column_name(MOUSE_UNKNOWN_BASE), "c1135");
    }

    #[test]
    fn scroll_labels_map_and_roundtrip() {
        assert_eq!(label_to_slot("m_scroll_up"), Some(SCROLL_BASE));
        assert_eq!(label_to_slot("m_scroll_down"), Some(SCROLL_BASE + 1));
        assert_eq!(label_to_slot("m_scroll_right"), Some(SCROLL_BASE + 2));
        assert_eq!(label_to_slot("m_scroll_left"), Some(SCROLL_BASE + 3));
        for label in SCROLL_LABELS {
            let slot = label_to_slot(label).unwrap();
            assert!(
                slot >= SCROLL_BASE && slot < SCROLL_BASE + SCROLL_LABELS.len() as u32,
                "scroll slot out of range for {label}"
            );
            assert_eq!(slot_to_label(slot).as_deref(), Some(*label));
        }
    }

    #[test]
    fn scroll_labels_do_not_collide_with_existing_ranges() {
        // Scroll block must sit strictly after the mouse_unknown block, so no
        // already-stored `unknown_*` / `mouse_unknown_*` column is reinterpreted.
        assert!(SCROLL_BASE >= MOUSE_UNKNOWN_BASE + MOUSE_UNKNOWN_BLOCK);
    }

    #[test]
    fn unmapped_label_is_none() {
        assert_eq!(label_to_slot("totally_made_up"), None);
    }

    #[test]
    fn legacy_mouse_prefix_aliases_to_m_prefix() {
        // Old databases used the `mouse_` prefix; after the rename to `m_` the
        // alias keeps them resolvable so long-table migration / decoding still
        // works.
        assert_eq!(label_to_slot("mouse_left"), label_to_slot("m_left"));
        assert_eq!(label_to_slot("mouse_scroll_up"), label_to_slot("m_scroll_up"));
        assert_eq!(label_to_slot("mouse_unknown_3"), label_to_slot("m_unknown_3"));
        assert!(label_to_slot("mouse_left").is_some());
        assert!(label_to_slot("mouse_scroll_up").is_some());
        assert!(label_to_slot("mouse_unknown_3").is_some());
    }

    #[test]
    fn media_labels_map_and_roundtrip() {
        assert_eq!(label_to_slot("media_volume_up"), Some(MEDIA_BASE));
        assert_eq!(label_to_slot("media_volume_down"), Some(MEDIA_BASE + 1));
        for label in MEDIA_LABELS {
            let slot = label_to_slot(label).unwrap();
            assert!(
                slot >= MEDIA_BASE && slot < MEDIA_BASE + MEDIA_LABELS.len() as u32,
                "media slot out of range for {label}"
            );
            assert_eq!(slot_to_label(slot).as_deref(), Some(*label));
        }
    }

    #[test]
    fn media_block_does_not_collide_with_existing_ranges() {
        // Media block must sit strictly after the scroll block, so no
        // already-stored `unknown_*` / `m_unknown_*` / scroll column is
        // reinterpreted.
        assert!(MEDIA_BASE >= SCROLL_BASE + SCROLL_LABELS.len() as u32);
    }

    #[test]
    fn legacy_cmd_r_aliases_to_meta_r() {
        // Old builds named the right Meta/Win key `cmd_r`; it must resolve to
        // the same slot as the current `meta_r` so legacy rows migrate.
        assert_eq!(label_to_slot("cmd_r"), label_to_slot("meta_r"));
        assert!(label_to_slot("cmd_r").is_some());
    }
}
