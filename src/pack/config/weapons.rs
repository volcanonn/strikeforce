//! External `config/strikeforce/weapons.json` loader, verbatim applier, and serializer.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::pack::json::{self, Value};
use crate::pack::weapon::{
    ActionType, AttachmentDef, FeedMode, FireModeMask, GunDef, JamSpec, SoundSet,
};

use super::push_escaped;
use super::tac_normalizer::normalize_imported_gun;

#[derive(Clone, Debug)]
pub(super) struct WeaponConfigEntry {
    pub(super) display_name: String,
    pub(super) category: String,
    pub(super) action_type: ActionType,
    pub(super) feed_mode: FeedMode,
    pub(super) mag_style: String,
    pub(super) ammo_key: String,
    pub(super) damage: Option<f32>,
    pub(super) pellets: Option<u8>,
    pub(super) armor_ignore: Option<f32>,
    pub(super) headshot_multiplier: Option<f32>,
    pub(super) projectile_speed: Option<f32>,
    pub(super) life_ticks: Option<u16>,
    pub(super) falloff_start: Option<f32>,
    pub(super) falloff_end: Option<f32>,
    pub(super) min_falloff_scale: Option<f32>,
    pub(super) explosive_radius: Option<f32>,
    pub(super) mag_capacity: Option<u16>,
    pub(super) supports_chamber_round: Option<bool>,
    pub(super) fire_modes: Vec<String>,
    pub(super) burst_count: Option<u8>,
    pub(super) rpm: f32,
    pub(super) hipfire_spread: Option<f32>,
    pub(super) ads_spread: Option<f32>,
    pub(super) move_inaccuracy: Option<f32>,
    pub(super) recoil_pitch: f32,
    pub(super) recoil_yaw: f32,
    pub(super) recoil_kick: f32,
    pub(super) ads_recoil_scale: f32,
    pub(super) scoped: bool,
    pub(super) zoom_fov: Option<f32>,
    pub(super) ads_ticks: Option<u8>,
    pub(super) tactical_reload_ticks: Option<u16>,
    pub(super) empty_reload_ticks: Option<u16>,
    pub(super) speed_reload_scale: Option<f32>,
    pub(super) jam_base: f32,
    pub(super) jam_heat_scale: f32,
    pub(super) clear_jam_ticks: u16,
    pub(super) hip_offset: [f32; 3],
    pub(super) ads_offset: [f32; 3],
    pub(super) arm_offset: [f32; 3],
    pub(super) sight_offset: Option<[f32; 3]>,
    pub(super) muzzle_offset: Option<[f32; 3]>,
    pub(super) fp_scale: Option<[f32; 3]>,
    pub(super) scope_mount: Option<[f32; 4]>,
    pub(super) keep_rail_with_iron_sight: bool,
    pub(super) allowed_attachments: Vec<String>,
    pub(super) animations: BTreeMap<String, String>,
    pub(super) sounds: BTreeMap<String, String>,
}

/// Load `config/strikeforce/weapons.json`, apply existing entries directly to `guns`,
/// normalize any newly imported TaC/TaCZ guns once (including resolving sound events and
/// compatible `allowed_attachments`), and persist the updated JSON config.
pub fn sync_and_apply_weapons_config<F>(
    config_path: &Path,
    guns: &mut [GunDef],
    attachments: &HashMap<String, AttachmentDef>,
    attachment_order: &[String],
    resolve_sound: F,
) where
    F: Fn(u16, &str) -> Option<String>,
{
    let mut entries = load_config_file(config_path);
    let mut dirty = !config_path.exists();

    for gun in guns.iter_mut() {
        if let Some(cfg) = entries.get(&gun.key) {
            apply_entry(gun, cfg);
        } else {
            let normalized =
                normalize_imported_gun(gun, attachments, attachment_order, &resolve_sound);
            apply_entry(gun, &normalized);
            entries.insert(gun.key.clone(), normalized);
            dirty = true;
        }
    }

    if dirty && !entries.is_empty() {
        if let Some(parent) = config_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json_text = serialize_config(&entries);
        let _ = fs::write(config_path, json_text);
    }
}

/// Apply in-memory `weapons.json` bytes directly onto `guns` (used for live server-to-client config sync!).
pub fn apply_weapons_bytes(bytes: &[u8], guns: &mut [GunDef]) {
    let entries = parse_config_bytes(bytes);
    for gun in guns.iter_mut() {
        if let Some(cfg) = entries.get(&gun.key) {
            apply_entry(gun, cfg);
        }
    }
}

pub(super) fn resolve_gun_sounds<F>(gun: &GunDef, resolve_sound: &F) -> BTreeMap<String, String>
where
    F: Fn(u16, &str) -> Option<String>,
{
    let mut out = BTreeMap::new();
    let slots: [(&str, Option<&str>); 8] = [
        ("fire", gun.sounds.fire.as_deref()),
        ("silenced_fire", gun.sounds.silenced_fire.as_deref()),
        ("dry_fire", gun.sounds.dry_fire.as_deref()),
        ("reload_tactical", gun.sounds.reload_tactical.as_deref()),
        ("reload_empty", gun.sounds.reload_empty.as_deref()),
        ("draw", gun.sounds.draw.as_deref()),
        ("inspect", gun.sounds.inspect.as_deref()),
        ("bolt_rack", gun.sounds.bolt_rack.as_deref()),
    ];
    for (slot, raw) in slots {
        if let Some(key) = raw {
            let path = resolve_sound(gun.pack_index, key).unwrap_or_else(|| key.to_string());
            out.insert(slot.to_string(), path);
        }
    }
    out
}

fn apply_entry(gun: &mut GunDef, cfg: &WeaponConfigEntry) {
    if !cfg.display_name.is_empty() {
        gun.display_name = cfg.display_name.clone();
    }
    if !cfg.category.is_empty() {
        gun.category = cfg.category.clone();
    }
    gun.action_type = cfg.action_type;
    gun.feed_mode = cfg.feed_mode;
    gun.mag_style = cfg.mag_style.clone();
    if !cfg.ammo_key.is_empty() {
        gun.ammo_key = cfg.ammo_key.clone();
    }
    if let Some(dmg) = cfg.damage {
        gun.ballistics.damage = dmg.max(0.1);
    }
    if let Some(p) = cfg.pellets {
        gun.ballistics.pellets = p.max(1);
    }
    if let Some(ai) = cfg.armor_ignore {
        gun.ballistics.armor_ignore = ai.clamp(0.0, 1.0);
    }
    if let Some(hm) = cfg.headshot_multiplier {
        gun.ballistics.headshot_multiplier = hm.max(1.0);
    }
    if let Some(sp) = cfg.projectile_speed {
        gun.ballistics.speed = sp.max(1.0);
    }
    if let Some(lt) = cfg.life_ticks {
        gun.ballistics.life_ticks = lt.max(1);
    }
    if let Some(fs) = cfg.falloff_start {
        gun.ballistics.falloff_start = fs.max(0.0);
    }
    if let Some(fe) = cfg.falloff_end {
        gun.ballistics.falloff_end = fe.max(1.0);
    }
    if let Some(mfs) = cfg.min_falloff_scale {
        gun.ballistics.min_falloff_scale = mfs.clamp(0.05, 1.0);
    }
    if let Some(er) = cfg.explosive_radius {
        gun.ballistics.explosive_radius = er.max(0.0);
    }
    if let Some(cap) = cfg.mag_capacity {
        gun.reload.mag_capacity = cap.max(1);
    }
    if let Some(scr) = cfg.supports_chamber_round {
        gun.reload.supports_chamber_round = scr;
    }
    if !cfg.fire_modes.is_empty() {
        let mut bits = 0u8;
        for m in &cfg.fire_modes {
            match m.trim().to_ascii_lowercase().as_str() {
                "safe" => bits |= FireModeMask::SAFE,
                "semi" => bits |= FireModeMask::SEMI,
                "burst" => bits |= FireModeMask::BURST,
                "auto" => bits |= FireModeMask::AUTO,
                _ => {}
            }
        }
        if bits != 0 {
            gun.fire.modes = FireModeMask::new(bits);
        }
    }
    // Pass all `weapons.json` config values verbatim (guard only against zero-division / negatives).
    if let Some(bc) = cfg.burst_count {
        gun.fire.burst_count = bc.max(1);
    }
    gun.fire.rpm = cfg.rpm.max(1.0);
    if let Some(hs) = cfg.hipfire_spread {
        gun.fire.hipfire_spread = hs.max(0.0);
    }
    if let Some(aspr) = cfg.ads_spread {
        gun.fire.ads_spread = aspr.max(0.0);
    }
    if let Some(mi) = cfg.move_inaccuracy {
        gun.fire.move_inaccuracy = mi.max(0.0);
    }
    gun.fire.recoil_pitch = cfg.recoil_pitch.max(0.0);
    gun.fire.recoil_yaw = cfg.recoil_yaw.max(0.0);
    gun.fire.recoil_kick = cfg.recoil_kick.max(0.0);
    gun.fire.ads_recoil_scale = cfg.ads_recoil_scale.max(0.0);
    gun.ads.scoped = cfg.scoped;
    if let Some(zf) = cfg.zoom_fov {
        gun.ads.fov_scale = zf.max(0.02);
    }
    if let Some(at) = cfg.ads_ticks {
        gun.ads.ads_ticks = at.max(1);
    }
    if let Some(t) = cfg.tactical_reload_ticks {
        gun.reload.tactical_reload_ticks = t.max(1);
    }
    if let Some(t) = cfg.empty_reload_ticks {
        gun.reload.empty_reload_ticks = t.max(1);
    }
    if let Some(s) = cfg.speed_reload_scale {
        gun.reload.speed_reload_scale = s.max(0.05);
    }
    gun.jam = JamSpec {
        base_jam_chance: cfg.jam_base.max(0.0),
        heat_jam_scale: cfg.jam_heat_scale.max(0.0),
        clear_jam_ticks: cfg.clear_jam_ticks.max(1),
    };
    gun.ads.hip_offset = glam::Vec3::from_array(cfg.hip_offset);
    gun.ads.ads_offset = glam::Vec3::from_array(cfg.ads_offset);
    gun.ads.arm_offset = glam::Vec3::from_array(cfg.arm_offset);
    if let Some(so) = cfg.sight_offset {
        gun.ads.sight_offset = glam::Vec3::from_array(so);
    }
    if let Some(mo) = cfg.muzzle_offset {
        gun.ads.muzzle_offset = glam::Vec3::from_array(mo);
    }
    if let Some(sc) = cfg.fp_scale {
        gun.ads.fp_scale = glam::Vec3::new(sc[0].max(0.01), sc[1].max(0.01), sc[2].max(0.01));
    }
    gun.ads.scope_mount = cfg.scope_mount;
    gun.ads.keep_rail_with_iron_sight = cfg.keep_rail_with_iron_sight;
    gun.allowed_attachments = cfg.allowed_attachments.clone().into_boxed_slice();
    if !cfg.animations.is_empty() {
        let anims: Vec<(String, String)> = cfg
            .animations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        gun.assets.animations = anims.into_boxed_slice();
    }
    if !cfg.sounds.is_empty() {
        gun.sounds = SoundSet {
            fire: cfg.sounds.get("fire").cloned(),
            silenced_fire: cfg.sounds.get("silenced_fire").cloned(),
            dry_fire: cfg.sounds.get("dry_fire").cloned(),
            reload_tactical: cfg.sounds.get("reload_tactical").cloned(),
            reload_empty: cfg.sounds.get("reload_empty").cloned(),
            draw: cfg.sounds.get("draw").cloned(),
            inspect: cfg.sounds.get("inspect").cloned(),
            bolt_rack: cfg.sounds.get("bolt_rack").cloned(),
        };
    }
}

fn read_vec3_opt(val: Option<&Value>, fallback: [f32; 3]) -> [f32; 3] {
    val.and_then(Value::as_vec3_f32).unwrap_or(fallback)
}

fn read_vec4_opt(val: Option<&Value>) -> Option<[f32; 4]> {
    let arr = val?.as_array()?;
    if arr.len() < 4 {
        return None;
    }
    Some([
        arr[0].as_f64()? as f32,
        arr[1].as_f64()? as f32,
        arr[2].as_f64()? as f32,
        arr[3].as_f64()? as f32,
    ])
}

fn load_config_file(path: &Path) -> BTreeMap<String, WeaponConfigEntry> {
    let Ok(bytes) = fs::read(path) else {
        return BTreeMap::new();
    };
    parse_config_bytes(&bytes)
}

fn parse_config_bytes(bytes: &[u8]) -> BTreeMap<String, WeaponConfigEntry> {
    let mut map = BTreeMap::new();
    let Ok(root) = json::from_slice(bytes) else {
        return map;
    };
    let Some(weapons) = root.get("weapons").and_then(Value::as_object) else {
        return map;
    };

    for (key, obj) in weapons {
        let allowed_attachments: Vec<String> = obj
            .get("allowed_attachments")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut animations = BTreeMap::new();
        if let Some(aobj) = obj.get("animations").and_then(Value::as_object) {
            for (ak, av) in aobj {
                if let Some(s) = av.as_str() {
                    animations.insert(ak.clone(), s.to_string());
                }
            }
        }
        let mut sounds = BTreeMap::new();
        if let Some(sobj) = obj.get("sounds").and_then(Value::as_object) {
            for (sk, sv) in sobj {
                if let Some(s) = sv.as_str() {
                    sounds.insert(sk.clone(), s.to_string());
                }
            }
        }
        let entry = WeaponConfigEntry {
            display_name: obj
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            category: obj
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("rifle")
                .to_string(),
            action_type: obj
                .get("action_type")
                .and_then(Value::as_str)
                .map(ActionType::from_str)
                .unwrap_or(ActionType::Auto),
            feed_mode: obj
                .get("feed_mode")
                .and_then(Value::as_str)
                .map(FeedMode::from_str)
                .unwrap_or(FeedMode::Mag),
            mag_style: obj
                .get("mag_style")
                .and_then(Value::as_str)
                .unwrap_or("rifle_stanag")
                .to_string(),
            ammo_key: obj
                .get("ammo_key")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            damage: obj.get("damage").and_then(Value::as_f64).map(|v| v as f32),
            pellets: obj.get("pellets").and_then(Value::as_u64).map(|v| v as u8),
            armor_ignore: obj
                .get("armor_ignore")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            headshot_multiplier: obj
                .get("headshot_multiplier")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            projectile_speed: obj
                .get("projectile_speed")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            life_ticks: obj
                .get("life_ticks")
                .and_then(Value::as_u64)
                .map(|v| v as u16),
            falloff_start: obj
                .get("falloff_start")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            falloff_end: obj
                .get("falloff_end")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            min_falloff_scale: obj
                .get("min_falloff_scale")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            explosive_radius: obj
                .get("explosive_radius")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            mag_capacity: obj
                .get("mag_capacity")
                .and_then(Value::as_u64)
                .map(|v| v as u16),
            supports_chamber_round: obj
                .get("supports_chamber_round")
                .and_then(Value::as_bool),
            fire_modes: obj
                .get("fire_modes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            burst_count: obj
                .get("burst_count")
                .and_then(Value::as_u64)
                .map(|v| v as u8),
            rpm: obj.get("rpm").and_then(Value::as_f64).unwrap_or(600.0) as f32,
            hipfire_spread: obj
                .get("hipfire_spread")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            ads_spread: obj
                .get("ads_spread")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            move_inaccuracy: obj
                .get("move_inaccuracy")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            recoil_pitch: obj
                .get("recoil_pitch")
                .and_then(Value::as_f64)
                .unwrap_or(2.0) as f32,
            recoil_yaw: obj
                .get("recoil_yaw")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            recoil_kick: obj
                .get("recoil_kick")
                .and_then(Value::as_f64)
                .unwrap_or(1.2) as f32,
            ads_recoil_scale: obj
                .get("ads_recoil_scale")
                .and_then(Value::as_f64)
                .unwrap_or(0.65) as f32,
            scoped: obj.get("scoped").and_then(Value::as_bool).unwrap_or(false),
            zoom_fov: obj
                .get("zoom_fov")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            ads_ticks: obj
                .get("ads_ticks")
                .and_then(Value::as_u64)
                .map(|v| v as u8),
            tactical_reload_ticks: obj
                .get("tactical_reload_ticks")
                .and_then(Value::as_u64)
                .map(|v| v as u16),
            empty_reload_ticks: obj
                .get("empty_reload_ticks")
                .and_then(Value::as_u64)
                .map(|v| v as u16),
            speed_reload_scale: obj
                .get("speed_reload_scale")
                .and_then(Value::as_f64)
                .map(|v| v as f32),
            jam_base: obj
                .get("jam_base")
                .and_then(Value::as_f64)
                .unwrap_or(0.0022) as f32,
            jam_heat_scale: obj
                .get("jam_heat_scale")
                .and_then(Value::as_f64)
                .unwrap_or(0.015) as f32,
            clear_jam_ticks: obj
                .get("clear_jam_ticks")
                .and_then(Value::as_u64)
                .unwrap_or(22) as u16,
            hip_offset: read_vec3_opt(obj.get("hip_offset"), [0.24, -0.24, -0.78]),
            ads_offset: read_vec3_opt(obj.get("ads_offset"), [0.0, -0.12, -0.46]),
            arm_offset: read_vec3_opt(obj.get("arm_offset"), [0.0, 0.0, 0.0]),
            sight_offset: obj
                .get("sight_offset")
                .map(|v| read_vec3_opt(Some(v), [0.0, 0.0, 0.0])),
            muzzle_offset: obj
                .get("muzzle_offset")
                .map(|v| read_vec3_opt(Some(v), [0.0, 0.5, -1.2])),
            fp_scale: obj
                .get("fp_scale")
                .map(|v| read_vec3_opt(Some(v), [1.0, 1.0, 1.0])),
            scope_mount: read_vec4_opt(obj.get("scope_mount")),
            keep_rail_with_iron_sight: obj
                .get("keep_rail_with_iron_sight")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            allowed_attachments,
            animations,
            sounds,
        };
        map.insert(key.clone(), entry);
    }
    map
}

fn serialize_config(entries: &BTreeMap<String, WeaponConfigEntry>) -> String {
    let mut out = String::with_capacity(entries.len() * 480);
    out.push_str("{\n  \"schema_version\": 1,\n  \"weapons\": {\n");
    for (idx, (key, e)) in entries.iter().enumerate() {
        out.push_str("    \"");
        push_escaped(&mut out, key);
        out.push_str("\": {\n");
        out.push_str("      \"display_name\": \"");
        push_escaped(&mut out, &e.display_name);
        out.push_str("\",\n");
        out.push_str("      \"category\": \"");
        push_escaped(&mut out, &e.category);
        out.push_str("\",\n");
        out.push_str("      \"action_type\": \"");
        out.push_str(e.action_type.as_str());
        out.push_str("\",\n");
        out.push_str("      \"feed_mode\": \"");
        out.push_str(e.feed_mode.as_str());
        out.push_str("\",\n");
        out.push_str("      \"mag_style\": \"");
        push_escaped(&mut out, &e.mag_style);
        out.push_str("\",\n");
        out.push_str("      \"ammo_key\": \"");
        push_escaped(&mut out, &e.ammo_key);
        out.push_str("\",\n");
        if let Some(d) = e.damage {
            let _ = writeln!(out, "      \"damage\": {d},");
        }
        if let Some(p) = e.pellets {
            let _ = writeln!(out, "      \"pellets\": {p},");
        }
        if let Some(ai) = e.armor_ignore {
            let _ = writeln!(out, "      \"armor_ignore\": {ai},");
        }
        if let Some(hm) = e.headshot_multiplier {
            let _ = writeln!(out, "      \"headshot_multiplier\": {hm},");
        }
        if let Some(sp) = e.projectile_speed {
            let _ = writeln!(out, "      \"projectile_speed\": {sp},");
        }
        if let Some(lt) = e.life_ticks {
            let _ = writeln!(out, "      \"life_ticks\": {lt},");
        }
        if let Some(fs) = e.falloff_start {
            let _ = writeln!(out, "      \"falloff_start\": {fs},");
        }
        if let Some(fe) = e.falloff_end {
            let _ = writeln!(out, "      \"falloff_end\": {fe},");
        }
        if let Some(mfs) = e.min_falloff_scale {
            let _ = writeln!(out, "      \"min_falloff_scale\": {mfs},");
        }
        if let Some(er) = e.explosive_radius {
            let _ = writeln!(out, "      \"explosive_radius\": {er},");
        }
        if let Some(c) = e.mag_capacity {
            let _ = writeln!(out, "      \"mag_capacity\": {c},");
        }
        if let Some(scr) = e.supports_chamber_round {
            let _ = writeln!(out, "      \"supports_chamber_round\": {scr},");
        }
        if !e.fire_modes.is_empty() {
            out.push_str("      \"fire_modes\": [");
            for (fi, fm) in e.fire_modes.iter().enumerate() {
                if fi > 0 {
                    out.push_str(", ");
                }
                out.push('"');
                push_escaped(&mut out, fm);
                out.push('"');
            }
            out.push_str("],\n");
        }
        if let Some(bc) = e.burst_count {
            let _ = writeln!(out, "      \"burst_count\": {bc},");
        }
        let _ = writeln!(out, "      \"rpm\": {},", e.rpm);
        if let Some(hs) = e.hipfire_spread {
            let _ = writeln!(out, "      \"hipfire_spread\": {hs},");
        }
        if let Some(aspr) = e.ads_spread {
            let _ = writeln!(out, "      \"ads_spread\": {aspr},");
        }
        if let Some(mi) = e.move_inaccuracy {
            let _ = writeln!(out, "      \"move_inaccuracy\": {mi},");
        }
        let _ = writeln!(out, "      \"recoil_pitch\": {},", e.recoil_pitch);
        let _ = writeln!(out, "      \"recoil_yaw\": {},", e.recoil_yaw);
        let _ = writeln!(out, "      \"recoil_kick\": {},", e.recoil_kick);
        let _ = writeln!(out, "      \"ads_recoil_scale\": {},", e.ads_recoil_scale);
        let _ = writeln!(out, "      \"scoped\": {},", e.scoped);
        if let Some(zf) = e.zoom_fov {
            let _ = writeln!(out, "      \"zoom_fov\": {zf},");
        }
        if let Some(at) = e.ads_ticks {
            let _ = writeln!(out, "      \"ads_ticks\": {at},");
        }
        if let Some(t) = e.tactical_reload_ticks {
            let _ = writeln!(out, "      \"tactical_reload_ticks\": {t},");
        }
        if let Some(t) = e.empty_reload_ticks {
            let _ = writeln!(out, "      \"empty_reload_ticks\": {t},");
        }
        if let Some(s) = e.speed_reload_scale {
            let _ = writeln!(out, "      \"speed_reload_scale\": {s},");
        }
        let _ = writeln!(out, "      \"jam_base\": {},", e.jam_base);
        let _ = writeln!(out, "      \"jam_heat_scale\": {},", e.jam_heat_scale);
        let _ = writeln!(out, "      \"clear_jam_ticks\": {},", e.clear_jam_ticks);
        let _ = writeln!(
            out,
            "      \"hip_offset\": [{:.3}, {:.3}, {:.3}],",
            e.hip_offset[0], e.hip_offset[1], e.hip_offset[2]
        );
        let _ = writeln!(
            out,
            "      \"ads_offset\": [{:.3}, {:.3}, {:.3}],",
            e.ads_offset[0], e.ads_offset[1], e.ads_offset[2]
        );
        if e.arm_offset.iter().any(|v| v.abs() > 1e-4) {
            let _ = writeln!(
                out,
                "      \"arm_offset\": [{:.3}, {:.3}, {:.3}],",
                e.arm_offset[0], e.arm_offset[1], e.arm_offset[2]
            );
        }
        if let Some(so) = e.sight_offset {
            let _ = writeln!(
                out,
                "      \"sight_offset\": [{:.3}, {:.3}, {:.3}],",
                so[0], so[1], so[2]
            );
        }
        if let Some(mo) = e.muzzle_offset {
            let _ = writeln!(
                out,
                "      \"muzzle_offset\": [{:.3}, {:.3}, {:.3}],",
                mo[0], mo[1], mo[2]
            );
        }
        if let Some(sc) = e.fp_scale {
            let _ = writeln!(
                out,
                "      \"fp_scale\": [{:.3}, {:.3}, {:.3}],",
                sc[0], sc[1], sc[2]
            );
        }
        if let Some(sm) = e.scope_mount {
            let _ = writeln!(
                out,
                "      \"scope_mount\": [{:.3}, {:.3}, {:.3}, {:.3}],",
                sm[0], sm[1], sm[2], sm[3]
            );
        }
        if e.keep_rail_with_iron_sight {
            out.push_str("      \"keep_rail_with_iron_sight\": true,\n");
        }
        out.push_str("      \"allowed_attachments\": [");
        for (ai, att_id) in e.allowed_attachments.iter().enumerate() {
            if ai > 0 {
                out.push_str(", ");
            }
            out.push('"');
            push_escaped(&mut out, att_id);
            out.push('"');
        }
        out.push_str("],\n");
        out.push_str("      \"animations\": {");
        if !e.animations.is_empty() {
            out.push('\n');
            for (ai, (ak, av)) in e.animations.iter().enumerate() {
                out.push_str("        \"");
                push_escaped(&mut out, ak);
                out.push_str("\": \"");
                push_escaped(&mut out, av);
                out.push('"');
                if ai + 1 < e.animations.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("      },\n");
        } else {
            out.push_str("},\n");
        }
        out.push_str("      \"sounds\": {");
        if !e.sounds.is_empty() {
            out.push('\n');
            for (si, (sk, sv)) in e.sounds.iter().enumerate() {
                out.push_str("        \"");
                push_escaped(&mut out, sk);
                out.push_str("\": \"");
                push_escaped(&mut out, sv);
                out.push('"');
                if si + 1 < e.sounds.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("      }");
        } else {
            out.push('}');
        }
        out.push('\n');
        out.push_str("    }");
        if idx + 1 < entries.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  }\n}\n");
    out
}
