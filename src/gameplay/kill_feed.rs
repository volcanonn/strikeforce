//! CS:GO-style Kill Feed, kill-modifier bitmask, Minecraft tellraw-style JSON chat formatter,
//! and client-side kill feed + combat vignette state.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use mod_api::{EntityRef, ServerHost, Text, ToClient};

use crate::pack::json::{self, Value};
use crate::pack::weapon::ModSettings;

pub const MOD_HEADSHOT: u8 = 1 << 0;
pub const MOD_WALLBANG: u8 = 1 << 1;
pub const MOD_THROUGH_SMOKE: u8 = 1 << 2;
pub const MOD_FLASHED: u8 = 1 << 3;
pub const MOD_NOSCOPE: u8 = 1 << 4;
pub const MOD_EXPLOSIVE: u8 = 1 << 5;
pub const MOD_BLAZE: u8 = 1 << 6;

/// One kill event transmitted from Server -> Client for the top-right CS:GO-style Kill Feed HUD.
#[derive(Clone, Debug)]
pub struct KillFeedEntry {
    pub killer: String,
    pub weapon: String,
    pub victim: String,
    pub modifiers: u8,
    pub killer_is_player: bool,
    pub victim_is_player: bool,
    pub received_at: Instant,
}

impl KillFeedEntry {
    pub fn encode(&self) -> Vec<u8> {
        let kb = self.killer.as_bytes();
        let wb = self.weapon.as_bytes();
        let vb = self.victim.as_bytes();
        let kl = kb.len().min(64) as u8;
        let wl = wb.len().min(64) as u8;
        let vl = vb.len().min(64) as u8;
        let flags = u8::from(self.killer_is_player) | (u8::from(self.victim_is_player) << 1);
        let mut out = Vec::with_capacity(5 + kl as usize + wl as usize + vl as usize);
        out.push(self.modifiers);
        out.push(flags);
        out.push(kl);
        out.extend_from_slice(&kb[..kl as usize]);
        out.push(wl);
        out.extend_from_slice(&wb[..wl as usize]);
        out.push(vl);
        out.extend_from_slice(&vb[..vl as usize]);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 5 {
            return None;
        }
        let modifiers = bytes[0];
        let flags = bytes[1];
        let mut off = 2usize;
        let kl = *bytes.get(off)? as usize;
        off += 1;
        let killer = std::str::from_utf8(bytes.get(off..off + kl)?).ok()?.to_string();
        off += kl;
        let wl = *bytes.get(off)? as usize;
        off += 1;
        let weapon = std::str::from_utf8(bytes.get(off..off + wl)?).ok()?.to_string();
        off += wl;
        let vl = *bytes.get(off)? as usize;
        off += 1;
        let victim = std::str::from_utf8(bytes.get(off..off + vl)?).ok()?.to_string();
        Some(Self {
            killer,
            weapon,
            victim,
            modifiers,
            killer_is_player: (flags & 1) != 0,
            victim_is_player: (flags & 2) != 0,
            received_at: Instant::now(),
        })
    }
}

/// Filter a raw modifier bitmask through the server's `kf_show_*` settings.
pub fn filter_modifiers(raw: u8, s: &ModSettings) -> u8 {
    let mut out = 0u8;
    if (raw & MOD_HEADSHOT) != 0 && s.kf_show_headshot {
        out |= MOD_HEADSHOT;
    }
    if (raw & MOD_WALLBANG) != 0 && s.kf_show_wallbang {
        out |= MOD_WALLBANG;
    }
    if (raw & MOD_THROUGH_SMOKE) != 0 && s.kf_show_through_smoke {
        out |= MOD_THROUGH_SMOKE;
    }
    if (raw & MOD_FLASHED) != 0 && s.kf_show_flashed {
        out |= MOD_FLASHED;
    }
    if (raw & MOD_NOSCOPE) != 0 && s.kf_show_noscope {
        out |= MOD_NOSCOPE;
    }
    if (raw & MOD_EXPLOSIVE) != 0 && s.kf_show_explosive {
        out |= MOD_EXPLOSIVE;
    }
    if (raw & MOD_BLAZE) != 0 && s.kf_show_blaze {
        out |= MOD_BLAZE;
    }
    out
}

/// Format active modifier badges (`" HS WB SMOKE"`) cleanly for chat and HUD.
pub fn format_modifier_badges(mods: u8) -> String {
    let mut parts: Vec<&'static str> = Vec::new();
    if (mods & MOD_HEADSHOT) != 0 {
        parts.push("HS");
    }
    if (mods & MOD_WALLBANG) != 0 {
        parts.push("WB");
    }
    if (mods & MOD_THROUGH_SMOKE) != 0 {
        parts.push("SMOKE");
    }
    if (mods & MOD_FLASHED) != 0 {
        parts.push("FLASH");
    }
    if (mods & MOD_NOSCOPE) != 0 {
        parts.push("NOSCOPE");
    }
    if (mods & MOD_EXPLOSIVE) != 0 {
        parts.push("BLAST");
    }
    if (mods & MOD_BLAZE) != 0 {
        parts.push("FIRE");
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" {}", parts.join(" "))
    }
}

/// Parse a Minecraft tellraw-style JSON text template (with `{killer}`, `{weapon}`, `{modifiers}`,
/// `{victim}` placeholders) into a real styled `mod_api::Text` component tree!
pub fn render_tellraw_kill_text(
    format_json: &str,
    killer: &str,
    weapon: &str,
    modifiers: &str,
    victim: &str,
) -> Text {
    let subst = |raw: &str| -> String {
        raw.replace("{killer}", killer)
            .replace("{weapon}", weapon)
            .replace("{modifiers}", modifiers)
            .replace("{victim}", victim)
    };
    let build_node = |val: &Value| -> Option<Text> {
        match val {
            Value::String(s) => Some(Text::literal(subst(s))),
            Value::Object(_) => {
                let text = val.get("text").and_then(Value::as_str).unwrap_or("");
                let mut node = Text::literal(subst(text));
                if let Some(c) = val.get("color").and_then(Value::as_str) {
                    node.style.color = Some(c.to_string());
                }
                if let Some(b) = val.get("bold").and_then(Value::as_bool) {
                    node.style.bold = Some(b);
                }
                if let Some(b) = val.get("italic").and_then(Value::as_bool) {
                    node.style.italic = Some(b);
                }
                if let Some(b) = val.get("underlined").and_then(Value::as_bool) {
                    node.style.underlined = Some(b);
                }
                if let Some(b) = val.get("strikethrough").and_then(Value::as_bool) {
                    node.style.strikethrough = Some(b);
                }
                Some(node)
            }
            _ => None,
        }
    };

    if let Ok(parsed) = json::from_slice(format_json.as_bytes()) {
        if let Some(arr) = parsed.as_array() {
            let mut root = Text::literal("");
            for item in arr {
                if let Some(child) = build_node(item) {
                    root = root.append(child);
                }
            }
            return root;
        } else if let Some(single) = build_node(&parsed) {
            return single;
        }
    }
    Text::literal(format!("{killer} [{weapon}{modifiers}] {victim}"))
}

/// Resolve a clean display name for any living entity (player username or mob display name).
pub fn resolve_entity_name(host: &dyn ServerHost, ent: EntityRef, uuid: Option<u128>) -> (String, bool) {
    if let Some(u) = uuid
        && let Some(p) = host.player(u)
        && let Some(name) = p.name(host)
    {
        return (name, true);
    }
    if let Some(name) = ent.name(host)
        && !name.trim().is_empty()
    {
        let cleaned = name.trim();
        let short = cleaned.split_once(':').map(|(_, p)| p).unwrap_or(cleaned);
        if cleaned.contains(':') || cleaned.contains('_') {
            let pretty = short
                .split('_')
                .filter(|w| !w.is_empty())
                .map(|w| {
                    let mut ch = w.chars();
                    match ch.next() {
                        Some(c) => format!("{}{}", c.to_ascii_uppercase(), ch.as_str()),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            return (pretty, false);
        }
        return (cleaned.to_string(), false);
    }
    ("Target".to_string(), false)
}

/// Broadcast a validated kill to the CS:GO-style Kill Feed HUD and (optionally) tellraw chat!
#[allow(clippy::too_many_arguments)]
pub fn emit_kill_event(
    host: &mut dyn ServerHost,
    settings: &ModSettings,
    shooter_ent: EntityRef,
    shooter_uuid: Option<u128>,
    victim_ent: EntityRef,
    victim_uuid: Option<u128>,
    weapon_name: &str,
    raw_modifiers: u8,
    kill_feed_chan: Option<&ToClient<Vec<u8>>>,
) {
    let (victim, victim_is_player) = resolve_entity_name(host, victim_ent, victim_uuid);
    if !victim_is_player && !settings.kill_feed_show_mobs {
        return;
    }
    let (killer, killer_is_player) = resolve_entity_name(host, shooter_ent, shooter_uuid);
    let mods = filter_modifiers(raw_modifiers, settings);

    let entry = KillFeedEntry {
        killer: killer.clone(),
        weapon: weapon_name.to_string(),
        victim: victim.clone(),
        modifiers: mods,
        killer_is_player,
        victim_is_player,
        received_at: Instant::now(),
    };

    if settings.enable_kill_feed
        && let Some(chan) = kill_feed_chan
    {
        let _ = chan.send_to_all(host, &entry.encode());
    }
    if settings.enable_custom_kill_messages {
        let mod_str = format_modifier_badges(mods);
        let msg = render_tellraw_kill_text(
            &settings.kill_feed_format_json,
            &killer,
            weapon_name,
            &mod_str,
            &victim,
        );
        let players = host.players().server_players();
        for p in players {
            let _ = p.tell(host, msg.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Client-side Kill Feed queue + Combat Vignette state
// ---------------------------------------------------------------------------

static CLIENT_KILL_FEED: OnceLock<Mutex<Vec<KillFeedEntry>>> = OnceLock::new();
/// `(suppression_alpha, damage_alpha, last_step_time)`
static CLIENT_VIGNETTES: OnceLock<Mutex<(f32, f32, Instant)>> = OnceLock::new();

pub fn push_client_kill_feed(bytes: &[u8], max_entries: usize) {
    let Some(entry) = KillFeedEntry::decode(bytes) else {
        return;
    };
    let mut list = CLIENT_KILL_FEED
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    list.push(entry);
    let cap = max_entries.clamp(1, 12);
    if list.len() > cap {
        let excess = list.len() - cap;
        list.drain(0..excess);
    }
}

pub fn snapshot_client_kill_feed(duration_secs: f32, max_entries: usize) -> Vec<KillFeedEntry> {
    let mut list = CLIENT_KILL_FEED
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dur = duration_secs.max(1.0);
    list.retain(|e| e.received_at.elapsed().as_secs_f32() < dur);
    let cap = max_entries.clamp(1, 12);
    if list.len() > cap {
        let excess = list.len() - cap;
        list.drain(0..excess);
    }
    list.clone()
}

/// Apply a combat vignette pulse received from server (`0` = suppression near-miss, `1` = damage hit).
pub fn trigger_client_vignette(kind: u8, intensity: f32) {
    let mut st = CLIENT_VIGNETTES
        .get_or_init(|| Mutex::new((0.0, 0.0, Instant::now())))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dt = st.2.elapsed().as_secs_f32().clamp(0.0, 0.5);
    st.0 = (st.0 - dt * 1.45).max(0.0);
    st.1 = (st.1 - dt * 1.85).max(0.0);
    st.2 = Instant::now();
    let v = intensity.clamp(0.1, 1.0);
    if kind == 0 {
        st.0 = (st.0 + v * 0.55).min(0.85);
    } else {
        st.1 = (st.1 + v * 0.65).min(0.90);
    }
}

/// Decay & return current `(suppression_alpha, damage_alpha)` for HUD rendering.
pub fn sample_client_vignettes() -> (f32, f32) {
    let mut st = CLIENT_VIGNETTES
        .get_or_init(|| Mutex::new((0.0, 0.0, Instant::now())))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dt = st.2.elapsed().as_secs_f32().clamp(0.0, 0.25);
    st.0 = (st.0 - dt * 1.45).max(0.0);
    st.1 = (st.1 - dt * 1.85).max(0.0);
    st.2 = Instant::now();
    (st.0, st.1)
}

pub fn clear_client_combat_hud() {
    if let Some(kf) = CLIENT_KILL_FEED.get() {
        kf.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    if let Some(vg) = CLIENT_VIGNETTES.get() {
        let mut s = vg.lock().unwrap_or_else(|e| e.into_inner());
        s.0 = 0.0;
        s.1 = 0.0;
        s.2 = Instant::now();
    }
}
