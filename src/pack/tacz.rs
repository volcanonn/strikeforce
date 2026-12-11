//! Performant parser for Timeless and Classics Zero (TaCZ) `.zip` gunpacks
//! and TaCZ `.jar` archives (which embed the default gunpack under
//! `assets/tacz/custom/tacz_default_gun/`).
//!
//! Layout handled (with optional `root_prefix` for embedded `.jar` packs):
//! - `<prefix>data/<ns>/index/guns/<id>.json`
//! - `<prefix>data/<ns>/data/guns/<data_id>.json`
//! - `<prefix>assets/<ns>/display/guns/<display_id>.json`
//! - `<prefix>assets/<ns>/geo_models/gun/<model_id>.json`
//! - `<prefix>assets/<ns>/animations/<anim_id>.animation.json`
//! - `<prefix>assets/<ns>/textures/<tex_id>.png`

use std::collections::HashMap;

use glam::Vec3;
use super::json::{self, Value};

use super::weapon::{
    AdsSpec, AssetRefs, Ballistics, FireModeMask, FireStats, GunDef, GunId, JamSpec, PackFormat,
    ReloadSpec, SoundSet,
};

/// Parsed TaCZ gun index entry (`data/<ns>/index/guns/<id>.json`).
#[derive(Debug)]
pub struct TaczGunIndex {
    pub namespace: String,
    pub gun_id: String,
    pub display_name: String,
    pub category: String,
    pub data_ref: String,
    pub display_ref: String,
}

/// Parse a TaCZ `index/guns/<id>.json` file.
pub fn parse_sf_gun_index(
    namespace: &str,
    gun_id: &str,
    bytes: &[u8],
) -> Result<TaczGunIndex, String> {
    let v: Value =
        json::from_slice(bytes).map_err(|e| format!("invalid tacz index {gun_id}: {e}"))?;
    let display_name = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(gun_id)
        .to_string();
    let category = v
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("rifle")
        .to_string();
    let data_ref = v
        .get("data")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{namespace}:{gun_id}_data"));
    let display_ref = v
        .get("display")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{namespace}:{gun_id}_display"));

    Ok(TaczGunIndex {
        namespace: namespace.to_string(),
        gun_id: gun_id.to_string(),
        display_name,
        category,
        data_ref,
        display_ref,
    })
}

/// Resolve a TaCZ namespaced ref like `"tacz:ak47_data"` into `(ns, path)`.
pub fn split_ns<'a>(reference: &'a str, default_ns: &'a str) -> (&'a str, &'a str) {
    match reference.split_once(':') {
        Some((ns, p)) => (ns, p),
        None => (default_ns, reference),
    }
}

/// Parse a TaCZ gun data + optional display JSON into our unified `GunDef`.
pub fn parse_sf_gun(
    index: &TaczGunIndex,
    data_bytes: &[u8],
    display_bytes: Option<&[u8]>,
    root_prefix: &str,
    id: GunId,
    pack_index: u16,
    entry_index: &HashMap<String, usize>,
) -> Result<GunDef, String> {
    let data: Value = json::from_slice(data_bytes)
        .map_err(|e| format!("invalid tacz gun data {}: {e}", index.gun_id))?;

    let display: Option<Value> = display_bytes.and_then(|b| json::from_slice(b).ok());

    let ammo_key = data
        .get("ammo")
        .and_then(Value::as_str)
        .unwrap_or("tacz:ammo")
        .to_string();
    let mag_capacity = data
        .get("ammo_amount")
        .and_then(Value::as_u64)
        .unwrap_or(30) as u16;
    let rpm = data.get("rpm").and_then(Value::as_f64).unwrap_or(600.0) as f32;
    let weight_kg = data.get("weight").and_then(Value::as_f64).unwrap_or(3.5) as f32;

    // Fire modes: ["auto", "semi", "burst"]
    let mut mode_bits = FireModeMask::SAFE;
    if let Some(modes) = data.get("fire_mode").and_then(Value::as_array) {
        for m in modes {
            match m.as_str() {
                Some("semi") => mode_bits |= FireModeMask::SEMI,
                Some("burst") => mode_bits |= FireModeMask::BURST,
                Some("auto") => mode_bits |= FireModeMask::AUTO,
                _ => {}
            }
        }
    }
    if mode_bits == FireModeMask::SAFE {
        mode_bits |= FireModeMask::SEMI;
    }

    let burst_count = data
        .get("burst_data")
        .and_then(|b| b.get("count"))
        .and_then(Value::as_u64)
        .unwrap_or(3) as u8;

    let recoil = data.get("recoil");
    let recoil_pitch = recoil
        .and_then(|r| r.get("pitch"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|p| p.get("value"))
        .and_then(Value::as_array)
        .and_then(|v| v.first())
        .and_then(Value::as_f64)
        .unwrap_or(2.0)
        .abs() as f32;
    let recoil_yaw = recoil
        .and_then(|r| r.get("yaw"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|p| p.get("value"))
        .and_then(Value::as_array)
        .and_then(|v| v.first())
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .abs() as f32;

    let inaccuracy = data.get("inaccuracy");
    let hipfire_spread = inaccuracy
        .and_then(|i| i.get("stand"))
        .and_then(Value::as_f64)
        .unwrap_or(3.5) as f32;
    let ads_spread = inaccuracy
        .and_then(|i| i.get("aim"))
        .and_then(Value::as_f64)
        .unwrap_or(0.2) as f32;
    let move_inaccuracy = inaccuracy
        .and_then(|i| i.get("move"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0) as f32;

    let fire = FireStats {
        rpm,
        modes: FireModeMask::new(mode_bits),
        burst_count,
        recoil_pitch,
        recoil_yaw,
        recoil_kick: 1.0,
        ads_recoil_scale: 0.45,
        hipfire_spread,
        ads_spread,
        move_inaccuracy,
        weight_kg,
    };

    let bullet = data.get("bullet");
    let speed = bullet
        .and_then(|b| b.get("speed"))
        .and_then(Value::as_f64)
        .unwrap_or(180.0) as f32
        / 10.0; // TaCZ speed is m/s -> ~blocks/tick
    let life_ticks = (bullet
        .and_then(|b| b.get("life"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        * 20.0) as u16;
    let extra_dmg = bullet.and_then(|b| b.get("extra_damage"));

    let ballistics = Ballistics {
        damage: bullet
            .and_then(|b| b.get("damage"))
            .and_then(Value::as_f64)
            .unwrap_or(7.0) as f32,
        armor_ignore: extra_dmg
            .and_then(|e| e.get("armor_ignore"))
            .and_then(Value::as_f64)
            .unwrap_or(0.25) as f32,
        headshot_multiplier: extra_dmg
            .and_then(|e| e.get("head_shot_multiplier"))
            .and_then(Value::as_f64)
            .unwrap_or(1.75) as f32,
        speed,
        life_ticks: life_ticks.max(1),
        pellets: bullet
            .and_then(|b| b.get("bullet_amount"))
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as u8,
        falloff_start: 24.0,
        falloff_end: 96.0,
        min_falloff_scale: 0.35,
        explosive_radius: bullet
            .and_then(|b| b.get("explosion"))
            .and_then(|e| e.get("radius"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32,
    };

    let reload_obj = data.get("reload");
    let mag_fed = reload_obj
        .and_then(|r| r.get("type"))
        .and_then(Value::as_str)
        .map(|t| t != "fuel" && t != "inventory")
        .unwrap_or(true);
    let bolt_type = data.get("bolt").and_then(Value::as_str).unwrap_or("closed_bolt");
    let feed = reload_obj.and_then(|r| r.get("feed"));
    let tactical_secs = feed
        .and_then(|f| f.get("tactical"))
        .and_then(Value::as_f64)
        .unwrap_or(1.8);
    let empty_secs = feed
        .and_then(|f| f.get("empty"))
        .and_then(Value::as_f64)
        .unwrap_or(2.6);

    let reload = ReloadSpec {
        mag_fed,
        mag_capacity,
        supports_chamber_round: bolt_type == "closed_bolt" && mag_fed,
        tactical_reload_ticks: (tactical_secs * 20.0) as u16,
        empty_reload_ticks: (empty_secs * 20.0) as u16,
        speed_reload_scale: 0.72,
    };

    let aim_secs = data.get("aim_time").and_then(Value::as_f64).unwrap_or(0.2);
    let ads = AdsSpec {
        fov_scale: 0.82,
        ads_ticks: ((aim_secs * 20.0) as u8).max(1),
        sight_offset: Vec3::ZERO,
        muzzle_offset: Vec3::new(0.0, 0.5, -1.2),
        ..AdsSpec::default()
    };

    // Resolve model, texture, animation, and sound paths from display JSON.
    let mut model = None;
    let mut texture = None;
    let mut animations = Vec::new();
    let mut sound_set = SoundSet::default();

    if let Some(disp) = &display {
        if let Some(m_ref) = disp.get("model").and_then(Value::as_str) {
            let (mns, mpath) = split_ns(m_ref, &index.namespace);
            let candidate = format!("{root_prefix}assets/{mns}/geo_models/{mpath}.json");
            if entry_index.contains_key(&candidate) {
                model = Some(candidate);
            }
        }
        if let Some(t_ref) = disp.get("texture").and_then(Value::as_str) {
            let (tns, tpath) = split_ns(t_ref, &index.namespace);
            let candidate = format!("{root_prefix}assets/{tns}/textures/{tpath}.png");
            if entry_index.contains_key(&candidate) {
                texture = Some(candidate);
            }
        }
        if let Some(a_ref) = disp.get("animation").and_then(Value::as_str) {
            let (ans, apath) = split_ns(a_ref, &index.namespace);
            let candidate = format!("{root_prefix}assets/{ans}/animations/{apath}.animation.json");
            if entry_index.contains_key(&candidate) {
                animations.push(("all".to_string(), candidate));
            }
        }
        if let Some(s_obj) = disp.get("sounds").and_then(Value::as_object) {
            let get_s = |k: &str| s_obj.get(k).and_then(Value::as_str).map(str::to_string);
            sound_set.fire = get_s("shoot");
            sound_set.silenced_fire = get_s("silence");
            sound_set.dry_fire = get_s("dry_fire");
            sound_set.reload_tactical = get_s("reload_tactical");
            sound_set.reload_empty = get_s("reload_empty");
            sound_set.draw = get_s("draw");
            sound_set.inspect = get_s("inspect");
            sound_set.bolt_rack = get_s("bolt");
        }
    }

    Ok(GunDef {
        id,
        key: format!("{}:{}", index.namespace, index.gun_id),
        display_name: index.display_name.clone(),
        category: index.category.clone(),
        action_type: super::weapon::ActionType::Auto,
        feed_mode: super::weapon::FeedMode::Mag,
        mag_style: String::new(),
        ammo_key,
        pack_index,
        format: PackFormat::TaCZ,
        fire,
        ballistics,
        reload,
        jam: JamSpec::default(),
        ads,
        sounds: sound_set,
        allowed_attachments: Box::new([]),
        assets: AssetRefs {
            model,
            part_models: Box::new([]),
            texture,
            animations: animations.into_boxed_slice(),
        },
    })
}
