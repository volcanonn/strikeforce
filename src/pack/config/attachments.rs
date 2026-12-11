//! External `config/strikeforce/attachments.json` catalog loader, defaults, and serializer.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::pack::json::{self, Value};
use crate::pack::weapon::AttachmentDef;

use super::push_escaped;

/// Load `config/strikeforce/attachments.json`, generating the default editable catalog
/// if the file does not yet exist. Users can edit any stat or add brand-new custom attachments!
pub fn load_or_create_attachments_config(
    config_path: &Path,
) -> (HashMap<String, AttachmentDef>, Box<[String]>) {
    if !config_path.exists() {
        let defaults = default_attachments();
        if let Some(parent) = config_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(config_path, serialize_attachments(&defaults));
        let order: Vec<String> = defaults.iter().map(|a| a.id.clone()).collect();
        let map = defaults.into_iter().map(|a| (a.id.clone(), a)).collect();
        return (map, order.into_boxed_slice());
    }

    let Ok(bytes) = fs::read(config_path) else {
        return (HashMap::new(), Box::new([]));
    };
    parse_attachments_bytes(&bytes)
}

/// Parse `attachments.json` bytes into `(attachment_map, ordered_ids)` (used for disk load & live server sync).
pub fn parse_attachments_bytes(bytes: &[u8]) -> (HashMap<String, AttachmentDef>, Box<[String]>) {
    let Ok(root) = json::from_slice(bytes) else {
        return (HashMap::new(), Box::new([]));
    };
    let Some(atts) = root.get("attachments").and_then(Value::as_object) else {
        return (HashMap::new(), Box::new([]));
    };

    let mut map = HashMap::with_capacity(atts.len());
    let mut order: Vec<String> = Vec::with_capacity(atts.len());
    for (id, obj) in atts {
        let f = |k: &str, d: f32| -> f32 {
            obj.get(k)
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(d)
        };
        let b = |k: &str| -> bool { obj.get(k).and_then(Value::as_bool).unwrap_or(false) };
        let s = |k: &str, d: &str| -> String {
            obj.get(k)
                .and_then(Value::as_str)
                .unwrap_or(d)
                .to_string()
        };
        let part_models: Vec<String> = obj
            .get("part_models")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let replaces_part = obj
            .get("replaces_part")
            .and_then(Value::as_str)
            .filter(|x| !x.is_empty())
            .map(str::to_string);

        let def = AttachmentDef {
            id: id.clone(),
            display_name: s("display_name", id),
            slot: s("slot", "misc"),
            part_models: part_models.into_boxed_slice(),
            replaces_part,
            pros: s("pros", ""),
            cons: s("cons", ""),
            recoil_pitch_scale: f("recoil_pitch_scale", 1.0),
            recoil_yaw_scale: f("recoil_yaw_scale", 1.0),
            ads_time_scale: f("ads_time_scale", 1.0),
            reload_speed_scale: f("reload_speed_scale", 1.0),
            mag_capacity_scale: f("mag_capacity_scale", 1.0),
            hipfire_spread_scale: f("hipfire_spread_scale", 1.0),
            ads_spread_scale: f("ads_spread_scale", 1.0),
            walk_bob_scale: f("walk_bob_scale", 1.0),
            recoil_recovery_scale: f("recoil_recovery_scale", 1.0),
            fouling_scale: f("fouling_scale", 1.0),
            jam_chance_scale: f("jam_chance_scale", 1.0),
            falloff_range_scale: f("falloff_range_scale", 1.0),
            fire_volume_scale: f("fire_volume_scale", 1.0),
            muzzle_flash_scale: f("muzzle_flash_scale", 1.0),
            zoom_scale: f("zoom_scale", 1.0),
            ads_y_offset: f("ads_y_offset", 0.0),
            ads_z_offset: f("ads_z_offset", 0.0),
            reticle_y_offset: f("reticle_y_offset", 0.0),
            canted_roll_deg: f("canted_roll_deg", 0.0),
            optic_model: obj
                .get("optic_model")
                .and_then(Value::as_str)
                .filter(|x| !x.is_empty())
                .map(str::to_string),
            optic_rot_y_deg: f("optic_rot_y_deg", 0.0),
            optic_scale: f("optic_scale", 1.0),
            optic_rail_y: f("optic_rail_y", 8.0),
            optic_window_y: f("optic_window_y", 9.0),
            laser_color: obj
                .get("laser_color")
                .and_then(Value::as_str)
                .and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#').trim_start_matches("0x"), 16).ok()),
            laser_ir_only: b("laser_ir_only"),
            ir_vision: b("ir_vision"),
            skin_part: obj
                .get("skin_part")
                .and_then(Value::as_str)
                .filter(|x| !x.is_empty())
                .map(str::to_string),
            scoped_override: b("scoped_override"),
            silenced: b("silenced"),
            red_dot: b("red_dot"),
        };
        order.push(id.clone());
        map.insert(id.clone(), def);
    }
    (map, order.into_boxed_slice())
}

fn base_att(id: &str, display_name: &str, slot: &str) -> AttachmentDef {
    AttachmentDef {
        id: id.into(),
        display_name: display_name.into(),
        slot: slot.into(),
        part_models: Box::new([]),
        replaces_part: None,
        pros: String::new(),
        cons: String::new(),
        recoil_pitch_scale: 1.0,
        recoil_yaw_scale: 1.0,
        ads_time_scale: 1.0,
        reload_speed_scale: 1.0,
        mag_capacity_scale: 1.0,
        hipfire_spread_scale: 1.0,
        ads_spread_scale: 1.0,
        walk_bob_scale: 1.0,
        recoil_recovery_scale: 1.0,
        fouling_scale: 1.0,
        jam_chance_scale: 1.0,
        falloff_range_scale: 1.0,
        fire_volume_scale: 1.0,
        muzzle_flash_scale: 1.0,
        zoom_scale: 1.0,
        ads_y_offset: 0.0,
        ads_z_offset: 0.0,
        reticle_y_offset: 0.0,
        canted_roll_deg: 0.0,
        optic_model: None,
        optic_rot_y_deg: 0.0,
        optic_scale: 1.0,
        optic_rail_y: 8.0,
        optic_window_y: 9.0,
        laser_color: None,
        laser_ir_only: false,
        ir_vision: false,
        skin_part: None,
        scoped_override: false,
        silenced: false,
        red_dot: false,
    }
}

fn default_attachments() -> Vec<AttachmentDef> {
    vec![
        // --- MUZZLES ---
        AttachmentDef {
            part_models: vec!["muzzle_silencer".into()].into_boxed_slice(),
            replaces_part: Some("muzzle_default".into()),
            pros: "+ Silenced, No Flash, +10% Range, -15% Recoil".into(),
            cons: "- +35% Fouling/Jam Risk, +15% Slower ADS".into(),
            recoil_pitch_scale: 0.85,
            recoil_yaw_scale: 0.88,
            ads_time_scale: 1.15,
            fouling_scale: 1.35,
            falloff_range_scale: 1.10,
            fire_volume_scale: 0.60,
            muzzle_flash_scale: 0.0,
            silenced: true,
            ..base_att("suppressor", "Suppressor", "muzzle")
        },
        AttachmentDef {
            part_models: vec!["muzzle_brake".into()].into_boxed_slice(),
            replaces_part: Some("muzzle_default".into()),
            pros: "+ -24% Vertical Climb, Smaller Flash".into(),
            cons: "- +10% Horizontal Rattle, Louder Shot".into(),
            recoil_pitch_scale: 0.76,
            recoil_yaw_scale: 1.10,
            fire_volume_scale: 1.22,
            muzzle_flash_scale: 0.58,
            ..base_att("muzzle_brake", "Muzzle Brake", "muzzle")
        },
        AttachmentDef {
            part_models: vec!["muzzle_compensator".into()].into_boxed_slice(),
            replaces_part: Some("muzzle_default".into()),
            pros: "+ -26% Horizontal Sway, Faster Recovery".into(),
            cons: "- +8% Vertical Kick, Louder Shot".into(),
            recoil_pitch_scale: 1.08,
            recoil_yaw_scale: 0.74,
            recoil_recovery_scale: 1.18,
            fire_volume_scale: 1.16,
            muzzle_flash_scale: 0.75,
            ..base_att("compensator", "Compensator", "muzzle")
        },
        // --- 3D MOUNTED OPTICS & SCOPES ---
        // Every optic's orientation, scale, Picatinny rail seating Y, and glass window center Y
        // are visually verified against the actual TaC Blockbench JSON models and saved in `attachments.json`.
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/item/eotech_short.json".into()),
            optic_rot_y_deg: 0.0,
            optic_scale: 0.85,
            optic_rail_y: 7.65,
            optic_window_y: 9.87,
            pros: "+ EOTech 3D Holo, 1.35x Zoom, -35% ADS Spread".into(),
            cons: "- +8% Slower ADS".into(),
            ads_time_scale: 1.08,
            ads_spread_scale: 0.65,
            zoom_scale: 1.35,
            ads_z_offset: -0.06,
            red_dot: true,
            ..base_att("eotech", "EOTech Holo", "optic")
        },
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/special/aimpoint_t1.json".into()),
            optic_rot_y_deg: 0.0,
            optic_scale: 1.05,
            optic_rail_y: 6.70,
            optic_window_y: 8.68,
            pros: "+ Aimpoint T1 Riser 3D Optic, 1.45x Zoom, -38% ADS Spread".into(),
            cons: "- +10% Slower ADS".into(),
            ads_time_scale: 1.10,
            ads_spread_scale: 0.62,
            zoom_scale: 1.45,
            ads_z_offset: -0.06,
            red_dot: true,
            ..base_att("aimpoint_t1", "Aimpoint T1", "optic")
        },
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/special/coyote_sight.json".into()),
            optic_rot_y_deg: -90.0,
            optic_scale: 0.24,
            optic_rail_y: 1.08,
            optic_window_y: 9.65,
            pros: "+ Coyote Reflex, Wide View, Fast ADS".into(),
            cons: "- Slight Zoom (1.28x)".into(),
            ads_time_scale: 1.03,
            ads_spread_scale: 0.70,
            zoom_scale: 1.28,
            ads_z_offset: -0.05,
            red_dot: true,
            ..base_att("coyote_sight", "Coyote Red Dot", "optic")
        },
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/item/acog_4x_scope.json".into()),
            optic_rot_y_deg: 0.0,
            optic_scale: 0.78,
            optic_rail_y: 7.02,
            optic_window_y: 9.15,
            pros: "+ ACOG 4x Scope, -55% ADS Spread".into(),
            cons: "- +22% Slower ADS".into(),
            ads_time_scale: 1.22,
            ads_spread_scale: 0.45,
            zoom_scale: 3.4,
            scoped_override: true,
            ..base_att("acog_4x", "ACOG 4x Scope", "optic")
        },
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/item/lpvo_1_6.json".into()),
            optic_rot_y_deg: 0.0,
            optic_scale: 0.85,
            optic_rail_y: 7.06,
            optic_window_y: 9.25,
            pros: "+ LPVO 1-6x Optic, -60% ADS Spread".into(),
            cons: "- +26% Slower ADS".into(),
            ads_time_scale: 1.26,
            ads_spread_scale: 0.40,
            zoom_scale: 4.5,
            ads_z_offset: -0.08,
            scoped_override: true,
            ..base_att("lpvo_1_6", "LPVO 1-6x", "optic")
        },
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/item/8x_scope.json".into()),
            optic_rot_y_deg: 0.0,
            optic_scale: 0.85,
            optic_rail_y: 6.84,
            optic_window_y: 9.10,
            pros: "+ 8x Marksman Scope, -70% ADS Spread".into(),
            cons: "- +35% Slower ADS".into(),
            ads_time_scale: 1.35,
            ads_spread_scale: 0.30,
            zoom_scale: 6.0,
            ads_z_offset: -0.14,
            scoped_override: true,
            ..base_att("scope_8x", "8x Sniper Scope", "optic")
        },
        AttachmentDef {
            part_models: vec!["rail_scope".into()].into_boxed_slice(),
            replaces_part: Some("sight".into()),
            optic_model: Some("assets/tac/models/item/acog_4x_scope.json".into()),
            optic_rot_y_deg: 0.0,
            optic_scale: 0.80,
            optic_rail_y: 7.02,
            optic_window_y: 9.15,
            pros: "+ AN/PVS-14 IR Night Vision Optic, Reveals IR Lasers, 2.8x Zoom".into(),
            cons: "- +25% Slower ADS".into(),
            ads_time_scale: 1.25,
            ads_spread_scale: 0.48,
            zoom_scale: 2.8,
            scoped_override: true,
            ir_vision: true,
            ..base_att("optic_ir_nvg", "AN/PVS-14 IR Optic", "optic")
        },
        // --- TACTICAL LASERS ---
        AttachmentDef {
            part_models: vec!["laser_basic_device".into(), "laser_basic".into()].into_boxed_slice(),
            replaces_part: Some("side_rail_cover".into()),
            laser_color: Some(0xFF2828),
            pros: "+ Live Red Laser Beam, -35% Hipfire Spread".into(),
            cons: "- +4% Slower ADS".into(),
            ads_time_scale: 1.04,
            hipfire_spread_scale: 0.65,
            ..base_att("laser_red", "Red Tactical Laser", "laser")
        },
        AttachmentDef {
            part_models: vec!["laser_ir_device".into(), "laser_ir".into()].into_boxed_slice(),
            replaces_part: Some("side_rail_cover".into()),
            laser_color: Some(0x38FF64),
            laser_ir_only: true,
            pros: "+ PEQ-15 IR Laser (Invisible to naked eye; glowing under NVG / IR Optic), -42% Hipfire".into(),
            cons: "- Requires NVG [N] or IR Optic to see beam".into(),
            ads_time_scale: 0.92,
            hipfire_spread_scale: 0.58,
            ..base_att("laser_ir", "PEQ-15 IR Laser", "laser")
        },
        // --- UNDERBARREL GRIPS ---
        AttachmentDef {
            part_models: vec!["grip_tactical".into()].into_boxed_slice(),
            replaces_part: Some("grip_rail_cover".into()),
            pros: "+ -18% Recoil, -20% Hipfire Spread".into(),
            cons: "- +5% Slower ADS".into(),
            recoil_pitch_scale: 0.85,
            recoil_yaw_scale: 0.82,
            ads_time_scale: 1.05,
            hipfire_spread_scale: 0.80,
            ..base_att("tactical_grip", "Tactical Foregrip", "grip")
        },
        AttachmentDef {
            part_models: vec!["grip_light".into()].into_boxed_slice(),
            replaces_part: Some("grip_rail_cover".into()),
            pros: "+ -18% Faster ADS, -15% Walk Sway".into(),
            cons: "".into(),
            ads_time_scale: 0.82,
            walk_bob_scale: 0.85,
            recoil_recovery_scale: 1.15,
            ..base_att("light_grip", "Angled Light Grip", "grip")
        },
        // --- STOCKS ---
        AttachmentDef {
            part_models: vec!["stock_tactical".into()].into_boxed_slice(),
            replaces_part: Some("stock_default".into()),
            pros: "+ -18% Faster ADS, -22% Sway, -14% Recoil".into(),
            cons: "".into(),
            recoil_pitch_scale: 0.88,
            recoil_yaw_scale: 0.84,
            ads_time_scale: 0.82,
            walk_bob_scale: 0.78,
            recoil_recovery_scale: 1.20,
            ..base_att("tactical_stock", "Tactical Stock", "stock")
        },
        AttachmentDef {
            part_models: vec!["stock_light".into()].into_boxed_slice(),
            replaces_part: Some("stock_default".into()),
            pros: "+ -25% Faster ADS, -15% Hipfire Spread".into(),
            cons: "- +10% Vertical Kick".into(),
            recoil_pitch_scale: 1.10,
            ads_time_scale: 0.75,
            hipfire_spread_scale: 0.85,
            ..base_att("light_stock", "Skeleton Light Stock", "stock")
        },
        AttachmentDef {
            part_models: vec!["stock_heavy".into()].into_boxed_slice(),
            replaces_part: Some("stock_default".into()),
            pros: "+ -26% Recoil, -30% Sway, +28% Recovery".into(),
            cons: "- +18% Slower ADS".into(),
            recoil_pitch_scale: 0.74,
            recoil_yaw_scale: 0.74,
            ads_time_scale: 1.18,
            walk_bob_scale: 0.70,
            recoil_recovery_scale: 1.28,
            ..base_att("heavy_stock", "Heavy Precision Stock", "stock")
        },
        AttachmentDef {
            part_models: vec!["stock_folded".into()].into_boxed_slice(),
            replaces_part: Some("stock_default".into()),
            pros: "+ -32% Ultra-Fast ADS, -20% Hipfire Spread".into(),
            cons: "- +28% Recoil".into(),
            recoil_pitch_scale: 1.28,
            recoil_yaw_scale: 1.22,
            ads_time_scale: 0.68,
            hipfire_spread_scale: 0.80,
            ..base_att("folded_stock", "Folded Stock", "stock")
        },
        // --- MAGAZINES ---
        AttachmentDef {
            part_models: vec!["mag_extended".into()].into_boxed_slice(),
            replaces_part: Some("mag_standard".into()),
            pros: "+ +50% Magazine Capacity".into(),
            cons: "- +15% Slower Reload, +12% ADS, +20% Jam Risk".into(),
            ads_time_scale: 1.12,
            reload_speed_scale: 0.87,
            mag_capacity_scale: 1.5,
            jam_chance_scale: 1.20,
            ..base_att("extended_mag", "Extended Mag (+50%)", "magazine")
        },
        // --- NIGHT SIGHTS & GUN SKINS ---
        AttachmentDef {
            part_models: vec!["sight_light".into()].into_boxed_slice(),
            pros: "+ Glowing Tritium Night Sights, -12% ADS Spread".into(),
            cons: "".into(),
            ads_spread_scale: 0.88,
            ..base_att("tritium_sights", "Tritium Night Sights", "sights")
        },
        AttachmentDef {
            skin_part: Some("skin_spent".into()),
            pros: "+ Battle-Worn Custom 3D Skin".into(),
            cons: "".into(),
            ..base_att("skin_spent", "Battle-Worn Skin", "skin")
        },
    ]
}

fn serialize_attachments(list: &[AttachmentDef]) -> String {
    let mut out = String::with_capacity(list.len() * 520);
    out.push_str("{\n  \"schema_version\": 1,\n  \"attachments\": {\n");
    for (idx, a) in list.iter().enumerate() {
        out.push_str("    \"");
        push_escaped(&mut out, &a.id);
        out.push_str("\": {\n");
        out.push_str("      \"display_name\": \"");
        push_escaped(&mut out, &a.display_name);
        out.push_str("\",\n");
        out.push_str("      \"slot\": \"");
        push_escaped(&mut out, &a.slot);
        out.push_str("\",\n");
        out.push_str("      \"part_models\": [");
        for (pi, p) in a.part_models.iter().enumerate() {
            if pi > 0 {
                out.push_str(", ");
            }
            out.push('"');
            push_escaped(&mut out, p);
            out.push('"');
        }
        out.push_str("],\n");
        if let Some(rep) = &a.replaces_part {
            out.push_str("      \"replaces_part\": \"");
            push_escaped(&mut out, rep);
            out.push_str("\",\n");
        }
        out.push_str("      \"pros\": \"");
        push_escaped(&mut out, &a.pros);
        out.push_str("\",\n");
        out.push_str("      \"cons\": \"");
        push_escaped(&mut out, &a.cons);
        out.push_str("\",\n");
        out.push_str(&format!("      \"recoil_pitch_scale\": {},\n", a.recoil_pitch_scale));
        out.push_str(&format!("      \"recoil_yaw_scale\": {},\n", a.recoil_yaw_scale));
        out.push_str(&format!("      \"ads_time_scale\": {},\n", a.ads_time_scale));
        out.push_str(&format!("      \"reload_speed_scale\": {},\n", a.reload_speed_scale));
        out.push_str(&format!("      \"mag_capacity_scale\": {},\n", a.mag_capacity_scale));
        out.push_str(&format!("      \"hipfire_spread_scale\": {},\n", a.hipfire_spread_scale));
        out.push_str(&format!("      \"ads_spread_scale\": {},\n", a.ads_spread_scale));
        out.push_str(&format!("      \"walk_bob_scale\": {},\n", a.walk_bob_scale));
        out.push_str(&format!("      \"recoil_recovery_scale\": {},\n", a.recoil_recovery_scale));
        out.push_str(&format!("      \"fouling_scale\": {},\n", a.fouling_scale));
        out.push_str(&format!("      \"jam_chance_scale\": {},\n", a.jam_chance_scale));
        out.push_str(&format!("      \"falloff_range_scale\": {},\n", a.falloff_range_scale));
        out.push_str(&format!("      \"fire_volume_scale\": {},\n", a.fire_volume_scale));
        out.push_str(&format!("      \"muzzle_flash_scale\": {},\n", a.muzzle_flash_scale));
        out.push_str(&format!("      \"zoom_scale\": {},\n", a.zoom_scale));
        out.push_str(&format!("      \"ads_y_offset\": {},\n", a.ads_y_offset));
        out.push_str(&format!("      \"ads_z_offset\": {},\n", a.ads_z_offset));
        out.push_str(&format!("      \"reticle_y_offset\": {},\n", a.reticle_y_offset));
        out.push_str(&format!("      \"canted_roll_deg\": {},\n", a.canted_roll_deg));
        if let Some(om) = &a.optic_model {
            out.push_str("      \"optic_model\": \"");
            push_escaped(&mut out, om);
            out.push_str("\",\n");
            out.push_str(&format!("      \"optic_rot_y_deg\": {},\n", a.optic_rot_y_deg));
            out.push_str(&format!("      \"optic_scale\": {},\n", a.optic_scale));
            out.push_str(&format!("      \"optic_rail_y\": {},\n", a.optic_rail_y));
            out.push_str(&format!("      \"optic_window_y\": {},\n", a.optic_window_y));
        }
        if let Some(lc) = a.laser_color {
            out.push_str(&format!("      \"laser_color\": \"#{lc:06X}\",\n"));
        }
        if a.laser_ir_only {
            out.push_str("      \"laser_ir_only\": true,\n");
        }
        if a.ir_vision {
            out.push_str("      \"ir_vision\": true,\n");
        }
        if let Some(sp) = &a.skin_part {
            out.push_str("      \"skin_part\": \"");
            push_escaped(&mut out, sp);
            out.push_str("\",\n");
        }
        out.push_str(&format!("      \"scoped_override\": {},\n", a.scoped_override));
        out.push_str(&format!("      \"silenced\": {},\n", a.silenced));
        out.push_str(&format!("      \"red_dot\": {}\n", a.red_dot));
        out.push_str("    }");
        if idx + 1 < list.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  }\n}\n");
    out
}
