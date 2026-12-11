//! Global `config/strikeforce/settings.json` loader, serializer, and live OP command key/value editor.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::pack::json::{self, Value};
use crate::pack::weapon::ModSettings;

use super::push_escaped;

/// Load `config/strikeforce/settings.json`, generating an editable default settings file if missing.
pub fn load_or_create_settings(config_path: &Path) -> ModSettings {
    let def = ModSettings::default();
    if !config_path.exists() {
        if let Some(parent) = config_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(config_path, serialize_settings(&def));
        return def;
    }
    let Ok(bytes) = fs::read(config_path) else {
        return def;
    };
    parse_settings_bytes(&bytes).unwrap_or(def)
}

/// Parse `settings.json` bytes into a `ModSettings` struct (used both on disk load and live server sync).
pub fn parse_settings_bytes(bytes: &[u8]) -> Option<ModSettings> {
    let def = ModSettings::default();
    let root = json::from_slice(bytes).ok()?;
    let f32_v = |k: &str, d: f32| -> f32 {
        root.get(k)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(d)
    };
    let f64_v = |k: &str, d: f64| -> f64 { root.get(k).and_then(Value::as_f64).unwrap_or(d) };
    let u64_v = |k: &str, d: u64| -> u64 { root.get(k).and_then(Value::as_u64).unwrap_or(d) };
    let bool_v = |k: &str, d: bool| -> bool { root.get(k).and_then(Value::as_bool).unwrap_or(d) };
    let str_v = |k: &str, d: &str| -> String {
        root.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(d)
            .to_string()
    };
    Some(ModSettings {
        ammo_stack_size: u64_v("ammo_stack_size", def.ammo_stack_size as u64).clamp(1, 64) as u8,
        shotgun_shell_stack_size: u64_v(
            "shotgun_shell_stack_size",
            def.shotgun_shell_stack_size as u64,
        )
        .clamp(1, 64) as u8,
        rpg_rocket_stack_size: u64_v("rpg_rocket_stack_size", def.rpg_rocket_stack_size as u64)
            .clamp(1, 64) as u8,
        throwable_stack_size: u64_v("throwable_stack_size", def.throwable_stack_size as u64)
            .clamp(1, 64) as u8,
        stack_overflow_policy: str_v("stack_overflow_policy", &def.stack_overflow_policy),
        enable_subsonic_trails: bool_v("enable_subsonic_trails", def.enable_subsonic_trails),
        enable_survival_crafting: bool_v("enable_survival_crafting", def.enable_survival_crafting),
        bolt_cycle_secs: f32_v("bolt_cycle_secs", def.bolt_cycle_secs).max(0.05),
        pump_cycle_secs: f32_v("pump_cycle_secs", def.pump_cycle_secs).max(0.05),
        shell_reload_secs: f32_v("shell_reload_secs", def.shell_reload_secs).max(0.05),
        unload_secs: f32_v("unload_secs", def.unload_secs).max(0.05),
        fouling_per_shot: f32_v("fouling_per_shot", def.fouling_per_shot).max(0.0),
        fouling_cool_per_sec: f32_v("fouling_cool_per_sec", def.fouling_cool_per_sec).max(0.0),
        max_jam_chance: f32_v("max_jam_chance", def.max_jam_chance).clamp(0.0, 1.0),
        cant_angle_deg: f32_v("cant_angle_deg", def.cant_angle_deg).clamp(0.0, 85.0),
        viewmodel_fov_deg: f32_v("viewmodel_fov_deg", def.viewmodel_fov_deg).clamp(30.0, 110.0),
        scope_hide_ads: f32_v("scope_hide_ads", def.scope_hide_ads).clamp(0.1, 0.99),
        holo_dot_ads: f32_v("holo_dot_ads", def.holo_dot_ads).clamp(0.0, 0.99),
        throw_cooldown_ticks: u64_v("throw_cooldown_ticks", def.throw_cooldown_ticks),
        throw_gravity: f64_v("throw_gravity", def.throw_gravity).max(0.001),
        throw_speed: f64_v("throw_speed", def.throw_speed).max(0.1),
        frag_damage: f32_v("frag_damage", def.frag_damage).max(0.0),
        frag_radius: f64_v("frag_radius", def.frag_radius).max(0.5),
        frag_fuse_ticks: u64_v("frag_fuse_ticks", def.frag_fuse_ticks as u64).max(1) as u16,
        stun_radius: f64_v("stun_radius", def.stun_radius).max(0.5),
        stun_fuse_ticks: u64_v("stun_fuse_ticks", def.stun_fuse_ticks as u64).max(1) as u16,
        smoke_duration_ticks: u64_v("smoke_duration_ticks", def.smoke_duration_ticks as u64).max(20)
            as u16,
        smoke_fuse_ticks: u64_v("smoke_fuse_ticks", def.smoke_fuse_ticks as u64).max(1) as u16,
        decoy_duration_ticks: u64_v("decoy_duration_ticks", def.decoy_duration_ticks as u64).max(20)
            as u16,
        decoy_fuse_ticks: u64_v("decoy_fuse_ticks", def.decoy_fuse_ticks as u64).max(1) as u16,
        decoy_sound_gun: str_v("decoy_sound_gun", &def.decoy_sound_gun),
        molotov_burn_ticks: u64_v("molotov_burn_ticks", def.molotov_burn_ticks as u64).max(20)
            as u16,
        molotov_trail_delay_ticks: u64_v(
            "molotov_trail_delay_ticks",
            def.molotov_trail_delay_ticks as u64,
        ) as u16,
        molotov_arc_max_ticks: u64_v("molotov_arc_max_ticks", def.molotov_arc_max_ticks as u64)
            .max(1) as u16,
        ammo_box_mags: u64_v("ammo_box_mags", def.ammo_box_mags as u64) as u32,
        ammo_box_loose: u64_v("ammo_box_loose", def.ammo_box_loose as u64) as u32,
        ammo_box_shells: u64_v("ammo_box_shells", def.ammo_box_shells as u64) as u32,
        mag_hud_color_by_ammo_type: bool_v(
            "mag_hud_color_by_ammo_type",
            def.mag_hud_color_by_ammo_type,
        ),
        mag_tooltip_show_contents: bool_v(
            "mag_tooltip_show_contents",
            def.mag_tooltip_show_contents,
        ),
        plate_carrier_max_plates: u64_v(
            "plate_carrier_max_plates",
            def.plate_carrier_max_plates as u64,
        )
        .clamp(1, 6) as u8,
        plate_hp_per_plate: u64_v("plate_hp_per_plate", def.plate_hp_per_plate as u64)
            .clamp(1, 200) as u16,
        plate_base_absorb_fraction: f32_v(
            "plate_base_absorb_fraction",
            def.plate_base_absorb_fraction,
        )
        .clamp(0.0, 0.95),
        plate_ap_bypass_scale: f32_v("plate_ap_bypass_scale", def.plate_ap_bypass_scale)
            .clamp(0.0, 1.0),
        global_headshot_multiplier: f32_v(
            "global_headshot_multiplier",
            def.global_headshot_multiplier,
        )
        .clamp(0.1, 10.0),
        armor_penetration_scale: f32_v("armor_penetration_scale", def.armor_penetration_scale)
            .clamp(0.0, 5.0),
        enable_suppression_vignette: bool_v(
            "enable_suppression_vignette",
            def.enable_suppression_vignette,
        ),
        enable_damage_vignette: bool_v("enable_damage_vignette", def.enable_damage_vignette),
        enable_kill_feed: bool_v("enable_kill_feed", def.enable_kill_feed),
        kill_feed_show_mobs: bool_v("kill_feed_show_mobs", def.kill_feed_show_mobs),
        kill_feed_duration_secs: f32_v("kill_feed_duration_secs", def.kill_feed_duration_secs)
            .clamp(1.0, 30.0),
        kill_feed_max_entries: u64_v("kill_feed_max_entries", def.kill_feed_max_entries as u64)
            .clamp(1, 12) as u8,
        enable_custom_kill_messages: bool_v(
            "enable_custom_kill_messages",
            def.enable_custom_kill_messages,
        ),
        kill_feed_format_json: str_v("kill_feed_format_json", &def.kill_feed_format_json),
        kf_show_headshot: bool_v("kf_show_headshot", def.kf_show_headshot),
        kf_show_wallbang: bool_v("kf_show_wallbang", def.kf_show_wallbang),
        kf_show_through_smoke: bool_v("kf_show_through_smoke", def.kf_show_through_smoke),
        kf_show_flashed: bool_v("kf_show_flashed", def.kf_show_flashed),
        kf_show_noscope: bool_v("kf_show_noscope", def.kf_show_noscope),
        kf_show_explosive: bool_v("kf_show_explosive", def.kf_show_explosive),
        kf_show_blaze: bool_v("kf_show_blaze", def.kf_show_blaze),
    })
}

pub fn serialize_settings(s: &ModSettings) -> String {
    let mut out = String::with_capacity(2400);
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"schema_version\": 3,");
    let _ = writeln!(out, "  \"ammo_stack_size\": {},", s.ammo_stack_size);
    let _ = writeln!(
        out,
        "  \"shotgun_shell_stack_size\": {},",
        s.shotgun_shell_stack_size
    );
    let _ = writeln!(
        out,
        "  \"rpg_rocket_stack_size\": {},",
        s.rpg_rocket_stack_size
    );
    let _ = writeln!(
        out,
        "  \"throwable_stack_size\": {},",
        s.throwable_stack_size
    );
    out.push_str("  \"stack_overflow_policy\": \"");
    push_escaped(&mut out, &s.stack_overflow_policy);
    out.push_str("\",\n");
    let _ = writeln!(
        out,
        "  \"enable_subsonic_trails\": {},",
        s.enable_subsonic_trails
    );
    let _ = writeln!(
        out,
        "  \"enable_survival_crafting\": {},",
        s.enable_survival_crafting
    );
    let _ = writeln!(out, "  \"bolt_cycle_secs\": {},", s.bolt_cycle_secs);
    let _ = writeln!(out, "  \"pump_cycle_secs\": {},", s.pump_cycle_secs);
    let _ = writeln!(out, "  \"shell_reload_secs\": {},", s.shell_reload_secs);
    let _ = writeln!(out, "  \"unload_secs\": {},", s.unload_secs);
    let _ = writeln!(out, "  \"fouling_per_shot\": {},", s.fouling_per_shot);
    let _ = writeln!(out, "  \"fouling_cool_per_sec\": {},", s.fouling_cool_per_sec);
    let _ = writeln!(out, "  \"max_jam_chance\": {},", s.max_jam_chance);
    let _ = writeln!(out, "  \"cant_angle_deg\": {},", s.cant_angle_deg);
    let _ = writeln!(out, "  \"viewmodel_fov_deg\": {},", s.viewmodel_fov_deg);
    let _ = writeln!(out, "  \"scope_hide_ads\": {},", s.scope_hide_ads);
    let _ = writeln!(out, "  \"holo_dot_ads\": {},", s.holo_dot_ads);
    let _ = writeln!(out, "  \"throw_cooldown_ticks\": {},", s.throw_cooldown_ticks);
    let _ = writeln!(out, "  \"throw_gravity\": {},", s.throw_gravity);
    let _ = writeln!(out, "  \"throw_speed\": {},", s.throw_speed);
    let _ = writeln!(out, "  \"frag_damage\": {},", s.frag_damage);
    let _ = writeln!(out, "  \"frag_radius\": {},", s.frag_radius);
    let _ = writeln!(out, "  \"frag_fuse_ticks\": {},", s.frag_fuse_ticks);
    let _ = writeln!(out, "  \"stun_radius\": {},", s.stun_radius);
    let _ = writeln!(out, "  \"stun_fuse_ticks\": {},", s.stun_fuse_ticks);
    let _ = writeln!(out, "  \"smoke_duration_ticks\": {},", s.smoke_duration_ticks);
    let _ = writeln!(out, "  \"smoke_fuse_ticks\": {},", s.smoke_fuse_ticks);
    let _ = writeln!(out, "  \"decoy_duration_ticks\": {},", s.decoy_duration_ticks);
    let _ = writeln!(out, "  \"decoy_fuse_ticks\": {},", s.decoy_fuse_ticks);
    out.push_str("  \"decoy_sound_gun\": \"");
    push_escaped(&mut out, &s.decoy_sound_gun);
    out.push_str("\",\n");
    let _ = writeln!(out, "  \"molotov_burn_ticks\": {},", s.molotov_burn_ticks);
    let _ = writeln!(
        out,
        "  \"molotov_trail_delay_ticks\": {},",
        s.molotov_trail_delay_ticks
    );
    let _ = writeln!(
        out,
        "  \"molotov_arc_max_ticks\": {},",
        s.molotov_arc_max_ticks
    );
    let _ = writeln!(out, "  \"ammo_box_mags\": {},", s.ammo_box_mags);
    let _ = writeln!(out, "  \"ammo_box_loose\": {},", s.ammo_box_loose);
    let _ = writeln!(out, "  \"ammo_box_shells\": {},", s.ammo_box_shells);
    let _ = writeln!(
        out,
        "  \"mag_hud_color_by_ammo_type\": {},",
        s.mag_hud_color_by_ammo_type
    );
    let _ = writeln!(
        out,
        "  \"mag_tooltip_show_contents\": {},",
        s.mag_tooltip_show_contents
    );
    let _ = writeln!(
        out,
        "  \"plate_carrier_max_plates\": {},",
        s.plate_carrier_max_plates
    );
    let _ = writeln!(out, "  \"plate_hp_per_plate\": {},", s.plate_hp_per_plate);
    let _ = writeln!(
        out,
        "  \"plate_base_absorb_fraction\": {},",
        s.plate_base_absorb_fraction
    );
    let _ = writeln!(
        out,
        "  \"plate_ap_bypass_scale\": {},",
        s.plate_ap_bypass_scale
    );
    let _ = writeln!(
        out,
        "  \"global_headshot_multiplier\": {},",
        s.global_headshot_multiplier
    );
    let _ = writeln!(
        out,
        "  \"armor_penetration_scale\": {},",
        s.armor_penetration_scale
    );
    let _ = writeln!(
        out,
        "  \"enable_suppression_vignette\": {},",
        s.enable_suppression_vignette
    );
    let _ = writeln!(
        out,
        "  \"enable_damage_vignette\": {},",
        s.enable_damage_vignette
    );
    let _ = writeln!(out, "  \"enable_kill_feed\": {},", s.enable_kill_feed);
    let _ = writeln!(
        out,
        "  \"kill_feed_show_mobs\": {},",
        s.kill_feed_show_mobs
    );
    let _ = writeln!(
        out,
        "  \"kill_feed_duration_secs\": {},",
        s.kill_feed_duration_secs
    );
    let _ = writeln!(
        out,
        "  \"kill_feed_max_entries\": {},",
        s.kill_feed_max_entries
    );
    let _ = writeln!(
        out,
        "  \"enable_custom_kill_messages\": {},",
        s.enable_custom_kill_messages
    );
    out.push_str("  \"kill_feed_format_json\": \"");
    push_escaped(&mut out, &s.kill_feed_format_json);
    out.push_str("\",\n");
    let _ = writeln!(out, "  \"kf_show_headshot\": {},", s.kf_show_headshot);
    let _ = writeln!(out, "  \"kf_show_wallbang\": {},", s.kf_show_wallbang);
    let _ = writeln!(
        out,
        "  \"kf_show_through_smoke\": {},",
        s.kf_show_through_smoke
    );
    let _ = writeln!(out, "  \"kf_show_flashed\": {},", s.kf_show_flashed);
    let _ = writeln!(out, "  \"kf_show_noscope\": {},", s.kf_show_noscope);
    let _ = writeln!(out, "  \"kf_show_explosive\": {},", s.kf_show_explosive);
    let _ = writeln!(out, "  \"kf_show_blaze\": {}", s.kf_show_blaze);
    let _ = writeln!(out, "}}");
    out
}

/// Read any `settings.json` key by name as a human-readable string (for `/strikeforce config get`).
pub fn get_setting_value(s: &ModSettings, key: &str) -> Option<String> {
    Some(match key {
        "ammo_stack_size" => s.ammo_stack_size.to_string(),
        "shotgun_shell_stack_size" => s.shotgun_shell_stack_size.to_string(),
        "rpg_rocket_stack_size" => s.rpg_rocket_stack_size.to_string(),
        "throwable_stack_size" => s.throwable_stack_size.to_string(),
        "stack_overflow_policy" => s.stack_overflow_policy.clone(),
        "enable_subsonic_trails" => s.enable_subsonic_trails.to_string(),
        "enable_survival_crafting" => s.enable_survival_crafting.to_string(),
        "bolt_cycle_secs" => s.bolt_cycle_secs.to_string(),
        "pump_cycle_secs" => s.pump_cycle_secs.to_string(),
        "shell_reload_secs" => s.shell_reload_secs.to_string(),
        "unload_secs" => s.unload_secs.to_string(),
        "fouling_per_shot" => s.fouling_per_shot.to_string(),
        "fouling_cool_per_sec" => s.fouling_cool_per_sec.to_string(),
        "max_jam_chance" => s.max_jam_chance.to_string(),
        "cant_angle_deg" => s.cant_angle_deg.to_string(),
        "viewmodel_fov_deg" => s.viewmodel_fov_deg.to_string(),
        "scope_hide_ads" => s.scope_hide_ads.to_string(),
        "holo_dot_ads" => s.holo_dot_ads.to_string(),
        "throw_cooldown_ticks" => s.throw_cooldown_ticks.to_string(),
        "throw_gravity" => s.throw_gravity.to_string(),
        "throw_speed" => s.throw_speed.to_string(),
        "frag_damage" => s.frag_damage.to_string(),
        "frag_radius" => s.frag_radius.to_string(),
        "frag_fuse_ticks" => s.frag_fuse_ticks.to_string(),
        "stun_radius" => s.stun_radius.to_string(),
        "stun_fuse_ticks" => s.stun_fuse_ticks.to_string(),
        "smoke_duration_ticks" => s.smoke_duration_ticks.to_string(),
        "smoke_fuse_ticks" => s.smoke_fuse_ticks.to_string(),
        "decoy_duration_ticks" => s.decoy_duration_ticks.to_string(),
        "decoy_fuse_ticks" => s.decoy_fuse_ticks.to_string(),
        "decoy_sound_gun" => s.decoy_sound_gun.clone(),
        "molotov_burn_ticks" => s.molotov_burn_ticks.to_string(),
        "molotov_trail_delay_ticks" => s.molotov_trail_delay_ticks.to_string(),
        "molotov_arc_max_ticks" => s.molotov_arc_max_ticks.to_string(),
        "ammo_box_mags" => s.ammo_box_mags.to_string(),
        "ammo_box_loose" => s.ammo_box_loose.to_string(),
        "ammo_box_shells" => s.ammo_box_shells.to_string(),
        "mag_hud_color_by_ammo_type" => s.mag_hud_color_by_ammo_type.to_string(),
        "mag_tooltip_show_contents" => s.mag_tooltip_show_contents.to_string(),
        "plate_carrier_max_plates" => s.plate_carrier_max_plates.to_string(),
        "plate_hp_per_plate" => s.plate_hp_per_plate.to_string(),
        "plate_base_absorb_fraction" => s.plate_base_absorb_fraction.to_string(),
        "plate_ap_bypass_scale" => s.plate_ap_bypass_scale.to_string(),
        "global_headshot_multiplier" => s.global_headshot_multiplier.to_string(),
        "armor_penetration_scale" => s.armor_penetration_scale.to_string(),
        "enable_suppression_vignette" => s.enable_suppression_vignette.to_string(),
        "enable_damage_vignette" => s.enable_damage_vignette.to_string(),
        "enable_kill_feed" => s.enable_kill_feed.to_string(),
        "kill_feed_show_mobs" => s.kill_feed_show_mobs.to_string(),
        "kill_feed_duration_secs" => s.kill_feed_duration_secs.to_string(),
        "kill_feed_max_entries" => s.kill_feed_max_entries.to_string(),
        "enable_custom_kill_messages" => s.enable_custom_kill_messages.to_string(),
        "kill_feed_format_json" => s.kill_feed_format_json.clone(),
        "kf_show_headshot" => s.kf_show_headshot.to_string(),
        "kf_show_wallbang" => s.kf_show_wallbang.to_string(),
        "kf_show_through_smoke" => s.kf_show_through_smoke.to_string(),
        "kf_show_flashed" => s.kf_show_flashed.to_string(),
        "kf_show_noscope" => s.kf_show_noscope.to_string(),
        "kf_show_explosive" => s.kf_show_explosive.to_string(),
        "kf_show_blaze" => s.kf_show_blaze.to_string(),
        _ => return None,
    })
}

/// Mutate a `ModSettings` key live from `/strikeforce config set <key> <value>`.
pub fn set_setting_value(s: &mut ModSettings, key: &str, raw: &str) -> Result<String, String> {
    let val = raw.trim();
    let parse_bool = |v: &str| -> Result<bool, String> {
        match v.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(format!("expected true/false for '{key}', got '{v}'")),
        }
    };
    let parse_f32 = |v: &str| -> Result<f32, String> {
        v.parse::<f32>()
            .map_err(|_| format!("expected number for '{key}', got '{v}'"))
    };
    let parse_f64 = |v: &str| -> Result<f64, String> {
        v.parse::<f64>()
            .map_err(|_| format!("expected number for '{key}', got '{v}'"))
    };
    let parse_u64 = |v: &str| -> Result<u64, String> {
        v.parse::<u64>()
            .map_err(|_| format!("expected integer for '{key}', got '{v}'"))
    };
    match key {
        "ammo_stack_size" => s.ammo_stack_size = parse_u64(val)?.clamp(1, 64) as u8,
        "shotgun_shell_stack_size" => s.shotgun_shell_stack_size = parse_u64(val)?.clamp(1, 64) as u8,
        "rpg_rocket_stack_size" => s.rpg_rocket_stack_size = parse_u64(val)?.clamp(1, 64) as u8,
        "throwable_stack_size" => s.throwable_stack_size = parse_u64(val)?.clamp(1, 64) as u8,
        "stack_overflow_policy" => {
            if matches!(val, "truncate" | "keep" | "split_or_drop") {
                s.stack_overflow_policy = val.to_string();
            } else {
                return Err("expected truncate, keep, or split_or_drop".into());
            }
        }
        "enable_subsonic_trails" => s.enable_subsonic_trails = parse_bool(val)?,
        "enable_survival_crafting" => s.enable_survival_crafting = parse_bool(val)?,
        "bolt_cycle_secs" => s.bolt_cycle_secs = parse_f32(val)?.max(0.05),
        "pump_cycle_secs" => s.pump_cycle_secs = parse_f32(val)?.max(0.05),
        "shell_reload_secs" => s.shell_reload_secs = parse_f32(val)?.max(0.05),
        "unload_secs" => s.unload_secs = parse_f32(val)?.max(0.05),
        "fouling_per_shot" => s.fouling_per_shot = parse_f32(val)?.max(0.0),
        "fouling_cool_per_sec" => s.fouling_cool_per_sec = parse_f32(val)?.max(0.0),
        "max_jam_chance" => s.max_jam_chance = parse_f32(val)?.clamp(0.0, 1.0),
        "cant_angle_deg" => s.cant_angle_deg = parse_f32(val)?.clamp(0.0, 85.0),
        "viewmodel_fov_deg" => s.viewmodel_fov_deg = parse_f32(val)?.clamp(30.0, 110.0),
        "scope_hide_ads" => s.scope_hide_ads = parse_f32(val)?.clamp(0.1, 0.99),
        "holo_dot_ads" => s.holo_dot_ads = parse_f32(val)?.clamp(0.0, 0.99),
        "throw_cooldown_ticks" => s.throw_cooldown_ticks = parse_u64(val)?,
        "throw_gravity" => s.throw_gravity = parse_f64(val)?.max(0.001),
        "throw_speed" => s.throw_speed = parse_f64(val)?.max(0.1),
        "frag_damage" => s.frag_damage = parse_f32(val)?.max(0.0),
        "frag_radius" => s.frag_radius = parse_f64(val)?.max(0.5),
        "frag_fuse_ticks" => s.frag_fuse_ticks = parse_u64(val)?.max(1) as u16,
        "stun_radius" => s.stun_radius = parse_f64(val)?.max(0.5),
        "stun_fuse_ticks" => s.stun_fuse_ticks = parse_u64(val)?.max(1) as u16,
        "smoke_duration_ticks" => s.smoke_duration_ticks = parse_u64(val)?.max(20) as u16,
        "smoke_fuse_ticks" => s.smoke_fuse_ticks = parse_u64(val)?.max(1) as u16,
        "decoy_duration_ticks" => s.decoy_duration_ticks = parse_u64(val)?.max(20) as u16,
        "decoy_fuse_ticks" => s.decoy_fuse_ticks = parse_u64(val)?.max(1) as u16,
        "decoy_sound_gun" => s.decoy_sound_gun = val.to_string(),
        "molotov_burn_ticks" => s.molotov_burn_ticks = parse_u64(val)?.max(20) as u16,
        "molotov_trail_delay_ticks" => s.molotov_trail_delay_ticks = parse_u64(val)? as u16,
        "molotov_arc_max_ticks" => s.molotov_arc_max_ticks = parse_u64(val)?.max(1) as u16,
        "ammo_box_mags" => s.ammo_box_mags = parse_u64(val)? as u32,
        "ammo_box_loose" => s.ammo_box_loose = parse_u64(val)? as u32,
        "ammo_box_shells" => s.ammo_box_shells = parse_u64(val)? as u32,
        "mag_hud_color_by_ammo_type" => s.mag_hud_color_by_ammo_type = parse_bool(val)?,
        "mag_tooltip_show_contents" => s.mag_tooltip_show_contents = parse_bool(val)?,
        "plate_carrier_max_plates" => s.plate_carrier_max_plates = parse_u64(val)?.clamp(1, 6) as u8,
        "plate_hp_per_plate" => s.plate_hp_per_plate = parse_u64(val)?.clamp(1, 200) as u16,
        "plate_base_absorb_fraction" => s.plate_base_absorb_fraction = parse_f32(val)?.clamp(0.0, 0.95),
        "plate_ap_bypass_scale" => s.plate_ap_bypass_scale = parse_f32(val)?.clamp(0.0, 1.0),
        "global_headshot_multiplier" => s.global_headshot_multiplier = parse_f32(val)?.clamp(0.1, 10.0),
        "armor_penetration_scale" => s.armor_penetration_scale = parse_f32(val)?.clamp(0.0, 5.0),
        "enable_suppression_vignette" => s.enable_suppression_vignette = parse_bool(val)?,
        "enable_damage_vignette" => s.enable_damage_vignette = parse_bool(val)?,
        "enable_kill_feed" => s.enable_kill_feed = parse_bool(val)?,
        "kill_feed_show_mobs" => s.kill_feed_show_mobs = parse_bool(val)?,
        "kill_feed_duration_secs" => s.kill_feed_duration_secs = parse_f32(val)?.clamp(1.0, 30.0),
        "kill_feed_max_entries" => s.kill_feed_max_entries = parse_u64(val)?.clamp(1, 12) as u8,
        "enable_custom_kill_messages" => s.enable_custom_kill_messages = parse_bool(val)?,
        "kill_feed_format_json" => s.kill_feed_format_json = val.to_string(),
        "kf_show_headshot" => s.kf_show_headshot = parse_bool(val)?,
        "kf_show_wallbang" => s.kf_show_wallbang = parse_bool(val)?,
        "kf_show_through_smoke" => s.kf_show_through_smoke = parse_bool(val)?,
        "kf_show_flashed" => s.kf_show_flashed = parse_bool(val)?,
        "kf_show_noscope" => s.kf_show_noscope = parse_bool(val)?,
        "kf_show_explosive" => s.kf_show_explosive = parse_bool(val)?,
        "kf_show_blaze" => s.kf_show_blaze = parse_bool(val)?,
        _ => return Err(format!("unknown setting key '{key}'")),
    }
    Ok(get_setting_value(s, key).unwrap_or_default())
}
