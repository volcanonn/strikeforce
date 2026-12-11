//! One-time TaC Classic / TaCZ weapon import normalizer.
//!
//! Runs ONLY when a gun is not yet present in `config/strikeforce/weapons.json`.
//! Once written, runtime reads `weapons.json` verbatim via `weapons::apply_entry`.

use std::collections::{BTreeMap, HashMap};

use crate::pack::weapon::{ActionType, AttachmentDef, FeedMode, FireMode, GunDef, PackFormat};

use super::weapons::{WeaponConfigEntry, resolve_gun_sounds};
use super::{round2, round3, round4};

/// One-time normalization run ONLY when importing a new TaC / TaCZ gun not yet in `weapons.json`.
pub(super) fn normalize_imported_gun<F>(
    gun: &GunDef,
    attachments: &HashMap<String, AttachmentDef>,
    attachment_order: &[String],
    resolve_sound: &F,
) -> WeaponConfigEntry
where
    F: Fn(u16, &str) -> Option<String>,
{
    let short_name = gun
        .key
        .split_once(':')
        .map(|(_, s)| s)
        .unwrap_or(&gun.key)
        .to_ascii_lowercase();

    let display_name = if matches!(gun.format, PackFormat::TaCClassic | PackFormat::TaCZ) {
        normalize_display_name(&short_name, &gun.display_name)
    } else {
        gun.display_name.clone()
    };

    // Calibrate raw TaC/TaCZ recoil angles into crisp, realistic per-gun values.
    // Special real-world case: KRISS Vector uses the Super V downward-recoil system -> near-zero vertical climb!
    let (recoil_pitch, recoil_yaw, recoil_kick, ads_recoil_scale) =
        if short_name.contains("vector") {
            (0.15, 1.55, 1.35, 0.72)
        } else {
            match gun.category.as_str() {
                "smg" => (
                    (gun.fire.recoil_pitch * 0.85).clamp(0.9, 2.8),
                    (gun.fire.recoil_yaw * 0.65).clamp(0.6, 2.4),
                    (gun.fire.recoil_kick * 1.05).clamp(0.8, 2.6),
                    gun.fire.ads_recoil_scale,
                ),
                "pistol" => (
                    (gun.fire.recoil_pitch * 0.34).clamp(1.6, 7.0),
                    (gun.fire.recoil_yaw * 0.35).clamp(0.5, 2.2),
                    (gun.fire.recoil_kick * 1.05).clamp(0.9, 2.4),
                    gun.fire.ads_recoil_scale,
                ),
                "shotgun" => (
                    (gun.fire.recoil_pitch * 0.48).clamp(3.8, 8.8),
                    (gun.fire.recoil_yaw * 0.45).clamp(0.8, 3.2),
                    (gun.fire.recoil_kick * 1.45).clamp(1.6, 3.4),
                    gun.fire.ads_recoil_scale,
                ),
                "sniper" => (
                    (gun.fire.recoil_pitch * 0.68).clamp(3.5, 8.2),
                    (gun.fire.recoil_yaw * 0.40).clamp(0.4, 2.5),
                    (gun.fire.recoil_kick * 1.40).clamp(1.5, 3.2),
                    gun.fire.ads_recoil_scale,
                ),
                "mg" => (
                    (gun.fire.recoil_pitch * 0.78).clamp(1.8, 4.0),
                    (gun.fire.recoil_yaw * 0.75).clamp(1.1, 3.0),
                    (gun.fire.recoil_kick * 1.25).clamp(1.2, 2.8),
                    gun.fire.ads_recoil_scale,
                ),
                _ => (
                    (gun.fire.recoil_pitch * 0.78).clamp(1.3, 5.0),
                    (gun.fire.recoil_yaw * 0.52).clamp(0.5, 2.4),
                    (gun.fire.recoil_kick * 1.10).clamp(0.9, 2.8),
                    gun.fire.ads_recoil_scale,
                ),
            }
        };

    let mut animations = BTreeMap::new();
    for (k, v) in gun.assets.animations.iter() {
        animations.insert(k.clone(), v.clone());
    }

    let action_type = if short_name == "ai_awp"
        || short_name == "m24"
        || short_name == "mrad"
        || short_name.contains("bolt")
    {
        ActionType::Bolt
    } else if short_name.contains("m870") || short_name.contains("pump") {
        ActionType::Pump
    } else if short_name.starts_with("db_") || short_name.contains("double_barrel") {
        ActionType::Break
    } else if short_name.contains("python")
        || short_name.contains("revolver")
        || short_name.contains("sw_model")
        || short_name.contains("m1917")
    {
        ActionType::Revolver
    } else {
        ActionType::Auto
    };

    // Detect compatible attachments once based on 3D sub-models, scope rail mount, and gunskins.
    let allowed_attachments: Vec<String> = attachment_order
        .iter()
        .filter(|id| {
            attachments.get(*id).is_some_and(|def| {
                let has_part = def.part_models.iter().any(|pm| {
                    gun.assets
                        .part_models
                        .iter()
                        .any(|(part_name, _)| part_name == pm)
                });
                let has_skin = def.skin_part.as_deref().is_some_and(|sp| {
                    gun.assets
                        .part_models
                        .iter()
                        .any(|(part_name, _)| part_name == sp)
                });
                let has_optic_rail = def.optic_model.is_some() && gun.ads.scope_mount.is_some();
                has_part || has_skin || has_optic_rail
            })
        })
        .cloned()
        .collect();

    // Convert raw TaC/TaCZ firstperson & sight offsets ONCE into normalized editable viewmodel coordinates.
    let raw_delta = (gun.ads.fp_translation - glam::Vec3::new(-6.75, 3.75, -2.75)) / 16.0;
    let fp_delta = glam::Vec3::new(
        raw_delta.x.clamp(-0.10, 0.10),
        raw_delta.y.clamp(-0.06, 0.12),
        raw_delta.z.clamp(-0.14, 0.14),
    );
    let hip = glam::Vec3::new(0.24, -0.24, -0.78) + fp_delta * 0.55;
    let fp_sy = if gun.ads.fp_scale.y > 0.01 { gun.ads.fp_scale.y } else { 1.0 };
    let sight_y = if gun.ads.sight_offset.y.abs() > 0.1 {
        (-((gun.ads.sight_offset.y - 8.0) / 16.0) * (fp_sy * 0.65)).clamp(-0.34, 0.18)
    } else {
        -0.12
    };
    let sight_z = -0.46 + (gun.ads.sight_offset.z / 16.0).clamp(-0.14, 0.12) * 0.40;

    // Shotguns (except AA-12), revolvers, and single-shot launchers (RPG-7) feed loose shells/cartridges/rockets!
    let feed_mode = if (gun.category == "shotgun" && !short_name.contains("aa12") && !short_name.contains("aa_12"))
        || action_type == ActionType::Revolver
        || short_name == "rpg7"
    {
        FeedMode::Shell
    } else {
        FeedMode::Mag
    };
    // Open-bolt firearms, revolvers, break-action shotguns, and single-shot launchers cannot hold a +1 chambered round!
    // Closed-bolt tube-fed shotguns (Remington 870, Benelli M1014) DO hold 1 shell in the chamber + N in the tube.
    let supports_chamber_round = (gun.reload.supports_chamber_round
        || matches!(short_name.as_str(), "m870_classic" | "m1014"))
        && !matches!(action_type, ActionType::Break | ActionType::Revolver)
        && short_name != "rpg7"
        && !matches!(
            short_name.as_str(),
            "aa_12" | "aa12" | "uzi" | "micro_uzi" | "m1a1_smg" | "m249" | "m60" | "dp28"
        );
    let explosive_radius = if gun.ballistics.explosive_radius > 0.0 {
        Some(round2(gun.ballistics.explosive_radius))
    } else if short_name == "rpg7" {
        Some(5.5)
    } else {
        None
    };
    let mag_style = if feed_mode == FeedMode::Shell {
        String::new()
    } else if short_name.contains("aa12") {
        "drum".to_string()
    } else if gun.category == "mg" {
        "box".to_string()
    } else if gun.category == "sniper" {
        "sniper".to_string()
    } else if gun.category == "pistol" {
        "pistol".to_string()
    } else if gun.category == "smg" {
        "smg_stick".to_string()
    } else if short_name.starts_with("ak")
        || short_name.contains("rpk")
        || short_name.contains("sks")
        || short_name.contains("val")
        || short_name.contains("vss")
    {
        "rifle_ak".to_string()
    } else {
        "rifle_stanag".to_string()
    };

    let mut fire_modes = Vec::new();
    for (mode, name) in [
        (FireMode::Semi, "semi"),
        (FireMode::Burst, "burst"),
        (FireMode::Auto, "auto"),
    ] {
        if gun.fire.modes.contains(mode) {
            fire_modes.push(name.to_string());
        }
    }
    if fire_modes.is_empty() {
        fire_modes.push("semi".to_string());
    }
    // Include "safe" for firearms with manual safety selectors (revolvers, break-action shotguns, and Glocks lack manual safeties).
    if !matches!(action_type, ActionType::Revolver | ActionType::Break)
        && !short_name.starts_with("glock")
        && !short_name.starts_with("tti_g")
    {
        fire_modes.push("safe".to_string());
    }
    // Scoping is driven strictly by equipped optics (`scoped_override: true`), never forced on iron-sight snipers!
    let scoped = false;
    let zoom_fov = round2(gun.ads.fov_scale.clamp(0.15, 0.95));

    let (jam_base, jam_heat_scale) = realistic_jam_profile(&short_name, &gun.category, action_type);

    // On Benelli M1014, seat optics on its Picatinny rail (`Y=10.34, Z=1.5`) ahead of the baked-in rear ghost-ring sight.
    // On M60, move the feed-tray optic rail forward (`Z=4.0`) so mounted optics never clip the ADS camera near plane.
    let scope_mount = if short_name == "m1014" {
        Some([0.0, 10.34, 1.5, 1.0])
    } else if short_name == "m60" {
        gun.ads
            .scope_mount
            .map(|[x, y, _z, sc]| [x, y, 4.0, sc])
    } else {
        gun.ads.scope_mount
    };
    // Normalize ADS depth for models whose Blockbench geometry is shifted unusually far toward `+Z` (camera).
    let ads_z = match short_name.as_str() {
        "fn_fal" => -0.78,
        "m60" => -0.68,
        _ => sight_z,
    };
    // Normalize per-gun arm height ONLY for non-glTF compact pistols whose unscaled fallback arm sits near the slide.
    // All glTF-animated guns now use their exact native TaC hand transforms cleanly without needing overrides!
    let arm_offset = match short_name.as_str() {
        "tti_g34" => [0.0, -0.16, 0.0],
        _ => [0.0, 0.0, 0.0],
    };
    // On AA-12, the iron sight rests on top of `rail_scope` — normalize that once in the converter!
    let keep_rail_with_iron_sight = short_name == "aa_12" || short_name == "aa12";
    let fp_scale = Some([
        round3(gun.ads.fp_scale.x),
        round3(gun.ads.fp_scale.y),
        round3(gun.ads.fp_scale.z),
    ]);

    WeaponConfigEntry {
        display_name,
        category: gun.category.clone(),
        action_type,
        feed_mode,
        mag_style,
        ammo_key: gun.ammo_key.clone(),
        damage: Some(round2(if short_name == "rpg7" {
            gun.ballistics.damage.max(26.0)
        } else {
            gun.ballistics.damage
        })),
        pellets: Some(gun.ballistics.pellets.max(1)),
        armor_ignore: Some(round2(gun.ballistics.armor_ignore)),
        headshot_multiplier: Some(round2(gun.ballistics.headshot_multiplier)),
        projectile_speed: Some(round2(gun.ballistics.speed)),
        life_ticks: Some(gun.ballistics.life_ticks.max(1)),
        falloff_start: Some(round2(gun.ballistics.falloff_start)),
        falloff_end: Some(round2(gun.ballistics.falloff_end)),
        min_falloff_scale: Some(round2(gun.ballistics.min_falloff_scale)),
        explosive_radius,
        mag_capacity: Some(gun.reload.mag_capacity.max(1)),
        supports_chamber_round: Some(supports_chamber_round),
        fire_modes,
        burst_count: Some(gun.fire.burst_count.max(1)),
        rpm: gun.fire.rpm,
        hipfire_spread: Some(round2(gun.fire.hipfire_spread)),
        ads_spread: Some(round2(gun.fire.ads_spread)),
        move_inaccuracy: Some(round2(gun.fire.move_inaccuracy)),
        recoil_pitch: round2(recoil_pitch),
        recoil_yaw: round2(recoil_yaw),
        recoil_kick: round2(recoil_kick),
        ads_recoil_scale: round2(ads_recoil_scale),
        scoped,
        zoom_fov: Some(zoom_fov),
        ads_ticks: Some(gun.ads.ads_ticks.max(1)),
        tactical_reload_ticks: Some(gun.reload.tactical_reload_ticks),
        empty_reload_ticks: Some(gun.reload.empty_reload_ticks),
        speed_reload_scale: Some(round2(gun.reload.speed_reload_scale)),
        jam_base: round4(jam_base),
        jam_heat_scale: round4(jam_heat_scale),
        clear_jam_ticks: gun.jam.clear_jam_ticks,
        hip_offset: [round3(hip.x), round3(hip.y), round3(hip.z)],
        ads_offset: [0.0, round3(sight_y), round3(ads_z)],
        arm_offset,
        sight_offset: Some([
            round3(gun.ads.sight_offset.x),
            round3(gun.ads.sight_offset.y),
            round3(gun.ads.sight_offset.z),
        ]),
        muzzle_offset: Some([
            round3(gun.ads.muzzle_offset.x),
            round3(gun.ads.muzzle_offset.y),
            round3(gun.ads.muzzle_offset.z),
        ]),
        fp_scale,
        scope_mount,
        keep_rail_with_iron_sight,
        allowed_attachments,
        animations,
        sounds: resolve_gun_sounds(gun, resolve_sound),
    }
}

/// Real-world reliability calibration `(base_jam_chance, heat_jam_scale)` saved into `weapons.json`
/// on initial TaC import (always editable per-gun in `config/strikeforce/weapons.json`).
fn realistic_jam_profile(short_name: &str, category: &str, action_type: ActionType) -> (f32, f32) {
    // Mechanically ultra-reliable revolvers, break-action, pump-action, and bolt-action platforms.
    if short_name.contains("python")
        || short_name.contains("revolver")
        || short_name.contains("sw_model")
        || short_name.contains("m1917")
    {
        return (0.0002, 0.0008);
    }
    match action_type {
        ActionType::Break | ActionType::Revolver => return (0.0002, 0.0006),
        ActionType::Pump => return (0.0004, 0.0012),
        ActionType::Bolt => return (0.0005, 0.0015),
        ActionType::Auto => {}
    }
    // Modern striker-fired Glocks (G17, G19, TTI G34) — legendary ~1-in-2000+ reliability!
    if short_name.contains("glock_18") {
        return (0.0014, 0.0075); // full-auto G18C heats/fouls faster than semi Glocks
    }
    if short_name.contains("glock") || short_name.contains("g34") || short_name.contains("g17") {
        return (0.0005, 0.0022);
    }
    // Long-stroke piston AK / RPK / SKS / Galil / Type 81 family — famous mud/fouling tolerance!
    if short_name.starts_with("ak")
        || short_name.contains("rpk")
        || short_name.contains("sks")
        || short_name.contains("type81")
        || short_name.contains("galil")
    {
        return (0.0008, 0.0032);
    }
    // Modern short-stroke piston & military-proven duty rifles / SMGs (HK416, SCAR, MP5, P90, AUG, SIG MCX, FAL, G3).
    if short_name.contains("hk416")
        || short_name.contains("scar")
        || short_name.contains("mp5")
        || short_name.contains("sig_")
        || short_name.contains("mcx")
        || short_name.contains("aug")
        || short_name.contains("fn_fal")
        || short_name.contains("hk_g3")
        || short_name.contains("p90")
        || short_name.contains("ump")
        || short_name.contains("mp7")
        || short_name.contains("mp9")
        || short_name.contains("qbz")
    {
        return (0.0012, 0.0045);
    }
    // Modern duty pistols & combat semi-auto shotguns (CZ75, M9, USP, P226, Five-seveN, Benelli M1014).
    if short_name.contains("cz75")
        || short_name.contains("m9")
        || short_name.contains("usp")
        || short_name.contains("p226")
        || short_name.contains("five_seven")
        || short_name.contains("m1014")
        || short_name.contains("benelli")
    {
        return (0.0011, 0.0038);
    }
    // Modern direct-impingement AR-15s & KRISS Vector (clean when cool, sensitive to heavy fouling).
    if short_name == "m4"
        || short_name.contains("m16a4")
        || short_name.contains("mk18")
        || short_name.contains("mk47")
        || short_name.contains("spr15")
        || short_name.contains("vector")
        || short_name.contains("udp_9")
    {
        return (0.0016, 0.0062);
    }
    // Historically sensitive / high-pressure / early Vietnam / open-bolt / drum-fed / belt-fed platforms.
    if short_name.contains("m16a1") {
        return (0.0048, 0.0155); // early Vietnam M16A1 fouling
    }
    if short_name.contains("deagle") {
        return (0.0038, 0.0095); // high-pressure magnum gas pistol
    }
    if short_name.contains("aa_12") || short_name.contains("aa12") {
        return (0.0032, 0.0110); // full-auto drum shotgun
    }
    if short_name.contains("uzi")
        || short_name.contains("mac")
        || short_name.contains("tec")
        || short_name.contains("ppsh")
        || short_name.contains("thompson")
    {
        return (0.0034, 0.0115); // open-bolt / drum SMGs
    }
    if short_name.contains("m249") || short_name.contains("m60") || category == "mg" {
        return (0.0028, 0.0140); // belt-fed LMGs (reliable cool, heat-sensitive on long bursts)
    }
    if short_name.contains("m82") || short_name.contains("barrett") {
        return (0.0026, 0.0085); // .50 BMG semi-auto
    }
    if short_name.contains("as_val") || short_name.contains("vss") {
        return (0.0024, 0.0125); // integrally suppressed -> heavier carbon fouling
    }
    if short_name.contains("m1911") || short_name.contains("m1_garand") || short_name.contains("mk14") {
        return (0.0022, 0.0068);
    }
    match category {
        "pistol" => (0.0012, 0.0042),
        "smg" => (0.0018, 0.0068),
        "shotgun" => (0.0015, 0.0052),
        "sniper" => (0.0014, 0.0048),
        _ => (0.0018, 0.0065),
    }
}

fn normalize_display_name(short_name: &str, fallback: &str) -> String {
    match short_name {
        "vector45" => "KRISS Vector .45".to_string(),
        "ak47" => "AK-47".to_string(),
        "ai_awp" => "AWP".to_string(),
        "m249" => "M249 SAW".to_string(),
        "m82a2" => "Barrett M82A2".to_string(),
        "db_short" => "DB Short".to_string(),
        "deagle_357" => "Desert Eagle .357".to_string(),
        "colt_python" => "Colt Python".to_string(),
        "hk416_a5" => "HK416 A5".to_string(),
        "hk_mp5a5" => "MP5A5".to_string(),
        "hk_g3" => "HK G3".to_string(),
        "fn_fal" => "FN FAL".to_string(),
        "glock_17" => "Glock 17".to_string(),
        "glock_18" => "Glock 18C".to_string(),
        "m4" => "M4A1".to_string(),
        "m16a4" => "M16A4".to_string(),
        "m1911" => "M1911".to_string(),
        "m870_classic" => "Remington 870".to_string(),
        "m1014" => "Benelli M1014".to_string(),
        "aa_12" => "AA-12".to_string(),
        "micro_uzi" => "Micro Uzi".to_string(),
        "scar_h" => "SCAR-H".to_string(),
        "scar_l" => "SCAR-L".to_string(),
        "scar_mk20" => "SCAR Mk20".to_string(),
        "sig_mcx_spear" => "SIG MCX Spear".to_string(),
        "sks" => "SKS".to_string(),
        "sks_tactical" => "SKS Tactical".to_string(),
        "rpg7" => "RPG-7".to_string(),
        _ => fallback
            .split_whitespace()
            .map(|w| {
                if w.chars().any(|c| c.is_ascii_digit()) || w.len() <= 3 {
                    w.to_ascii_uppercase()
                } else {
                    w.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}
