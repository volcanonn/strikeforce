//! External JSON configuration (`settings.json`, `attachments.json`, `weapons.json`)
//! and one-time TaC/TaCZ import normalizer.
//!
//! - Existing entries in `config/strikeforce/*.json` are applied verbatim with zero runtime
//!   name-guessing or category inference.
//! - Newly discovered TaC / TaCZ weapons are normalized ONCE by `tac_normalizer` and persisted.

mod attachments;
mod settings;
mod tac_normalizer;
mod weapons;

pub use attachments::{load_or_create_attachments_config, parse_attachments_bytes};
pub use settings::{
    get_setting_value, load_or_create_settings, parse_settings_bytes, serialize_settings,
    set_setting_value,
};
pub use weapons::{apply_weapons_bytes, sync_and_apply_weapons_config};

pub(super) fn push_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
}

#[inline]
pub(super) fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

#[inline]
pub(super) fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

#[inline]
pub(super) fn round4(v: f32) -> f32 {
    (v * 10_000.0).round() / 10_000.0
}
