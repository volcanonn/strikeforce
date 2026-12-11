//! Performant parser for Timeless and Classics Classic (`tac-*.jar`, MC 1.18.2):
//! - `data/tac/guns/*.json` -> unified `GunDef`
//! - `assets/tac/models/special/*.json` -> unified `ModelGeometry`
//! - `assets/tac/animations/*.gltf` -> unified `AnimationClip` (with zero-dep base64 decoder)

use std::collections::HashMap;

use glam::{Quat, Vec3};
use super::json::{self, Value};

use super::model::{
    AnimNode, AnimationClip, Bone, BoneTrack, Cuboid, FaceDir, FaceUv, Interp, ModelGeometry,
    QuatKeyframe, RotationTrack, Vec3Keyframe,
};
use super::weapon::{
    AdsSpec, AssetRefs, Ballistics, FireModeMask, FireStats, GunDef, GunId, JamSpec, PackFormat,
    ReloadSpec, SoundSet,
};

/// Parse a TaC Classic `data/tac/guns/<name>.json` file into a unified `GunDef`.
pub fn parse_tac_gun_json(
    gun_name: &str,
    bytes: &[u8],
    item_display_bytes: Option<&[u8]>,
    id: GunId,
    pack_index: u16,
    entry_index: &HashMap<String, usize>,
) -> Result<GunDef, String> {
    let v: Value =
        json::from_slice(bytes).map_err(|e| format!("invalid tac gun {gun_name}: {e}"))?;

    let general = v.get("general");
    let proj = v.get("projectile");
    let reloads = v.get("reloads");
    let sounds = v.get("sounds");
    let display = v.get("display");
    let modules = v.get("modules");

    // Fire modes from rateSelector: TaC uses 1 = semi, 2 = auto, 3 = burst.
    let no_manual_safety = gun_name.contains("python")
        || gun_name.contains("revolver")
        || gun_name.starts_with("db_")
        || gun_name == "glock_17"
        || gun_name == "tti_g34";
    let mut mode_bits = if no_manual_safety { 0 } else { FireModeMask::SAFE };
    if let Some(sel) = general
        .and_then(|g| g.get("rateSelector"))
        .and_then(Value::as_array)
    {
        for m in sel {
            match m.as_u64() {
                Some(1) => mode_bits |= FireModeMask::SEMI,
                Some(2) => mode_bits |= FireModeMask::AUTO,
                Some(3) => mode_bits |= FireModeMask::BURST,
                _ => {}
            }
        }
    }
    if (mode_bits & !FireModeMask::SAFE) == 0 {
        let auto = general
            .and_then(|g| g.get("auto"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        mode_bits |= FireModeMask::SEMI;
        if auto {
            mode_bits |= FireModeMask::AUTO;
        }
    }

    let raw_rpm = f32_at(general, "rate", 600.0);
    // Some TaC Classic JSONs (e.g. `sks.json`) accidentally store ticks-per-shot (e.g. 4) instead of RPM.
    let rpm = if raw_rpm > 0.0 && raw_rpm < 30.0 {
        (1200.0 / raw_rpm).clamp(60.0, 1200.0)
    } else {
        raw_rpm.clamp(30.0, 1800.0)
    };
    let fire = FireStats {
        rpm,
        modes: FireModeMask::new(mode_bits),
        burst_count: u64_at(general, "burstCount", 3) as u8,
        recoil_pitch: f32_at(general, "recoilAngle", 2.0),
        recoil_yaw: f32_at(general, "horizontalRecoilAngle", 1.2),
        recoil_kick: f32_at(general, "recoilKick", 1.0),
        ads_recoil_scale: (1.0 - f32_at(general, "recoilAdsReduction", 0.3)).clamp(0.1, 1.0),
        hipfire_spread: f32_at(general, "hipFireInaccuracy", 4.0),
        ads_spread: f32_at(general, "firstShotSpread", 0.2),
        move_inaccuracy: f32_at(general, "movementInaccuracy", 0.75),
        weight_kg: f32_at(general, "weightKilo", 3.5),
    };

    let speed = f32_at(proj, "speed", 16.0);
    let life = u64_at(proj, "life", 12) as u16;
    let max_range = (speed * life as f32).max(16.0);

    let ballistics = Ballistics {
        damage: f32_at(proj, "damage", 7.0),
        armor_ignore: f32_at(proj, "armorIgnore", 0.25).clamp(0.0, 1.0),
        headshot_multiplier: (1.0 + f32_at(proj, "headDamage", 0.75)).max(1.0),
        speed,
        life_ticks: life,
        pellets: u64_at(general, "projectileAmount", 1).max(1) as u8,
        falloff_start: max_range * f32_at(proj, "decayStart", 0.2),
        falloff_end: max_range * f32_at(proj, "decayEnd", 1.0),
        min_falloff_scale: f32_at(proj, "minDecayMultiplier", 0.35),
        explosive_radius: if gun_name == "rpg7" { 5.5 } else { 0.0 },
    };

    let mag_fed = reloads
        .and_then(|r| r.get("magFed"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let open_bolt = reloads
        .and_then(|r| r.get("openBolt"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let tactical_ticks = u64_at(reloads, "reloadMagTimer", 36) as u16;
    let extra_empty = u64_at(reloads, "additionalReloadEmptyMagTimer", 18) as u16;
    let reload = ReloadSpec {
        mag_fed,
        mag_capacity: u64_at(reloads, "maxAmmo", 30) as u16,
        supports_chamber_round: !open_bolt,
        tactical_reload_ticks: tactical_ticks,
        empty_reload_ticks: tactical_ticks.saturating_add(extra_empty),
        speed_reload_scale: 0.72,
    };

    let zoom = modules.and_then(|m| m.get("zoom"));
    let flash = display.and_then(|d| d.get("flash"));
    let (fp_translation, fp_rotation, fp_scale) = item_display_bytes
        .and_then(|b| json::from_slice(b).ok())
        .and_then(|iv| {
            let fp = iv.get("display")?.get("firstperson_righthand")?;
            Some((
                read_vec3_arr(fp.get("translation"), Vec3::new(-6.75, 3.75, -2.75)),
                read_vec3_arr(fp.get("rotation"), Vec3::ZERO),
                read_vec3_arr(fp.get("scale"), Vec3::ONE),
            ))
        })
        .unwrap_or((Vec3::new(-6.75, 3.75, -2.75), Vec3::ZERO, Vec3::ONE));

    let scope_mount = modules
        .and_then(|m| m.get("attachments"))
        .and_then(|a| a.get("scope"))
        .map(|s| {
            [
                f32_at(Some(s), "xOffset", 0.0),
                f32_at(Some(s), "yOffset", 11.0),
                f32_at(Some(s), "zOffset", 4.0),
                f32_at(Some(s), "scale", 1.0),
            ]
        });

    let ads = AdsSpec {
        fov_scale: f32_at(zoom, "fovModifier", 0.8),
        ads_ticks: 4,
        sight_offset: Vec3::new(
            f32_at(zoom, "xOffset", 0.0),
            f32_at(zoom, "yOffset", 0.0),
            f32_at(zoom, "zOffset", 0.0),
        ),
        muzzle_offset: Vec3::new(
            f32_at(flash, "xOffset", 0.0),
            f32_at(flash, "yOffset", 8.0),
            f32_at(flash, "zOffset", -16.0),
        ),
        fp_translation,
        fp_rotation,
        fp_scale,
        scope_mount,
        ..AdsSpec::default()
    };

    let sound_set = SoundSet {
        fire: str_at(sounds, "fire"),
        silenced_fire: str_at(sounds, "silencedFire"),
        dry_fire: str_at(sounds, "cock"),
        reload_tactical: str_at(sounds, "reloadNormal")
            .or_else(|| str_at(sounds, "reloadLoop")),
        reload_empty: str_at(sounds, "reloadEmpty")
            .or_else(|| str_at(sounds, "reloadEndEmpty")),
        draw: str_at(sounds, "draw"),
        inspect: str_at(sounds, "inspect"),
        bolt_rack: str_at(sounds, "pullBolt")
            .or_else(|| str_at(sounds, "pump"))
            .or_else(|| str_at(sounds, "cock")),
    };

    let ammo_key = str_at(proj, "item").unwrap_or_else(|| "tac:ammo".to_string());
    let category = infer_category(gun_name, &fire, &ballistics, &reload);
    let jam = JamSpec::default();

    // Discover matching model, part models, and glTF animations from the archive index.
    // Some guns (e.g. `sks`) store their model under `<name>_tactical.json`.
    let model_base = {
        let exact = format!("assets/tac/models/special/{gun_name}.json");
        let tactical = format!("assets/tac/models/special/{gun_name}_tactical.json");
        if entry_index.contains_key(&exact) {
            Some((gun_name.to_string(), exact))
        } else if entry_index.contains_key(&tactical) {
            Some((format!("{gun_name}_tactical"), tactical))
        } else {
            None
        }
    };
    let (part_prefix, model) = match model_base {
        Some((prefix, path)) => (prefix, Some(path)),
        None => (gun_name.to_string(), None),
    };

    let part_suffixes = [
        ("barrel", "_barrel.json"),
        ("barrel_standard", "_barrel_standard.json"),
        ("barrel_extended", "_barrel_extended.json"),
        ("hand_guard_default", "_hand_guard_default.json"),
        ("hand_guard_extended", "_hand_guard_extended.json"),
        ("bolt", "_bolt.json"),
        ("bolt_handle", "_bolt_handle.json"),
        ("bolt_tail", "_bolt_tail.json"),
        ("slide", "_slide.json"),
        ("slide_light", "_slide_light.json"),
        ("pump", "_pump.json"),
        ("hammer", "_hammer.json"),
        ("handle", "_handle.json"),
        ("handle_extra", "_handle_extra.json"),
        ("pull", "_pull.json"),
        ("cap", "_cap.json"),
        ("bipod", "_bipod.json"),
        ("release", "_release.json"),
        ("rotate", "_rotate.json"),
        ("mag", "_mag.json"),
        ("mag_standard", "_mag_standard.json"),
        ("mag_extended", "_mag_extended.json"),
        ("mag_drum", "_mag_drum.json"),
        ("bullet_chain", "_bullet_chain.json"),
        ("bullet_chain_cover", "_bullet_chain_cover.json"),
        ("rocket", "_rocket.json"),
        ("muzzle_default", "_muzzle_default.json"),
        ("muzzle_silencer", "_muzzle_silencer.json"),
        ("muzzle_brake", "_muzzle_brake.json"),
        ("muzzle_compensator", "_muzzle_compensator.json"),
        ("rail_scope", "_rail_scope.json"),
        ("carry", "_carry.json"),
        ("scope_default", "_scope_default.json"),
        ("sight", "_sight.json"),
        ("sight_light", "_sight_light.json"),
        ("sight_folded", "_sight_folded.json"),
        ("sight_folded_light", "_sight_folded_light.json"),
        ("grip_tactical", "_grip_tactical.json"),
        ("grip_light", "_grip_light.json"),
        ("grip_rail_cover", "_grip_rail_cover.json"),
        ("side_rail_cover", "_side_rail_cover.json"),
        ("top_rail_cover", "_top_rail_cover.json"),
        ("rail_cover_under", "_rail_cover_under.json"),
        ("stock_default", "_stock_default.json"),
        ("stock_tactical", "_stock_tactical.json"),
        ("stock_light", "_stock_light.json"),
        ("stock_heavy", "_stock_heavy.json"),
        ("stock_folded", "_stock_folded.json"),
        ("laser_basic_device", "_laser_basic_device.json"),
        ("laser_basic", "_laser_basic.json"),
        ("laser_ir_device", "_laser_ir_device.json"),
        ("laser_ir", "_laser_ir.json"),
        ("bullet", "_bullet.json"),
    ];
    let mut part_models = Vec::new();
    for (part_name, suffix) in part_suffixes {
        let p = format!("assets/tac/models/special/{part_prefix}{suffix}");
        if entry_index.contains_key(&p) {
            part_models.push((part_name.to_string(), p));
        }
    }
    // Discover 3D gunskin body models (`assets/tac/models/gunskin/<gun>/<gun>_<skin>_body.json`).
    let skin_prefix = format!("assets/tac/models/gunskin/{gun_name}/{gun_name}_");
    for path in entry_index.keys() {
        if let Some(rest) = path.strip_prefix(&skin_prefix)
            && let Some(skin_name) = rest.strip_suffix("_body.json")
            && !skin_name.is_empty()
        {
            part_models.push((format!("skin_{skin_name}"), path.clone()));
        }
    }

    // Map TaC's mismatched animation file prefixes (e.g. `db_short` -> `db_shotgun_*.gltf`,
    // `m870_classic` -> `m870_*.gltf`, `deagle_357` -> `deagle_50_*.gltf`, `type81_x` -> `type81_*.gltf`,
    // `sks` -> `sks_tactical_*.gltf`) and discover multi-stage shell reloads + pump animations!
    let anim_alias: Option<&str> = match gun_name {
        "db_short" => Some("db_shotgun"),
        "m870_classic" => Some("m870"),
        "deagle_357" => Some("deagle_50"),
        "type81_x" => Some("type81"),
        "sks" => Some("sks_tactical"),
        _ => None,
    };
    let anim_suffixes: [(&str, &[&str]); 11] = [
        ("idle", &["_static.gltf"]),
        ("draw", &["_draw.gltf"]),
        ("inspect", &["_inspect.gltf"]),
        ("inspect_empty", &["_inspect_empty.gltf"]),
        ("reload_tactical", &["_reload_norm.gltf"]),
        ("reload_empty", &["_reload_empty.gltf"]),
        ("reload", &["_reload.gltf"]),
        ("reload_intro", &["_reload_intro.gltf"]),
        ("reload_loop", &["_reload_loop.gltf"]),
        (
            "reload_end",
            &[
                "_reload_norm_end.gltf",
                "_reload_normal_end.gltf",
                "_reload_empty_end.gltf",
                "_reload_end.gltf",
            ],
        ),
        ("bolt", &["_bolt.gltf", "_pump.gltf"]),
    ];
    let compact_name = gun_name.replace('_', "");
    let mut anim_prefixes: Vec<&str> = Vec::with_capacity(3);
    anim_prefixes.push(gun_name);
    if let Some(alias) = anim_alias {
        anim_prefixes.push(alias);
    }
    if compact_name != gun_name {
        anim_prefixes.push(compact_name.as_str());
    }
    let mut animations = Vec::new();
    for (anim_name, suffixes) in anim_suffixes {
        'find_anim: for pref in &anim_prefixes {
            for suf in suffixes {
                let p = format!("assets/tac/animations/{pref}{suf}");
                if entry_index.contains_key(&p) {
                    animations.push((anim_name.to_string(), p));
                    break 'find_anim;
                }
            }
        }
    }

    Ok(GunDef {
        id,
        key: format!("tac:{gun_name}"),
        display_name: prettify_name(gun_name),
        category,
        action_type: super::weapon::ActionType::Auto,
        feed_mode: super::weapon::FeedMode::Mag,
        mag_style: String::new(),
        ammo_key,
        pack_index,
        format: PackFormat::TaCClassic,
        fire,
        ballistics,
        reload,
        jam,
        ads,
        sounds: sound_set,
        allowed_attachments: Box::new([]),
        assets: AssetRefs {
            model,
            part_models: part_models.into_boxed_slice(),
            texture: None, // Resolved from the model JSON's `textures` map
            animations: animations.into_boxed_slice(),
        },
    })
}

/// Parse a TaC Classic Minecraft JSON special model (`assets/tac/models/special/*.json`)
/// into our unified `ModelGeometry` format.
pub fn parse_mc_item_model(name: &str, bytes: &[u8]) -> Result<ModelGeometry, String> {
    let v: Value =
        json::from_slice(bytes).map_err(|e| format!("invalid mc model {name}: {e}"))?;

    let tex_size = v
        .get("texture_size")
        .and_then(Value::as_array)
        .map(|a| {
            [
                a.first().and_then(Value::as_u64).unwrap_or(16) as u16,
                a.get(1).and_then(Value::as_u64).unwrap_or(16) as u16,
            ]
        })
        .unwrap_or([16, 16]);

    let mut textures = Vec::new();
    let mut tex_key_to_idx: HashMap<String, u16> = HashMap::new();
    if let Some(tex_map) = v.get("textures").and_then(Value::as_object) {
        for (k, val) in tex_map {
            if k == "particle" {
                continue;
            }
            if let Some(s) = val.as_str() {
                let idx = textures.len() as u16;
                textures.push(s.to_string());
                tex_key_to_idx.insert(format!("#{k}"), idx);
                tex_key_to_idx.insert(k.clone(), idx);
            }
        }
    }

    // Strip accidentally baked-in duplicate attachment groups from base TaC gun JSONs
    // (`fn_fal.json` embeds `fn_fal_tactical_stock`; `mk14.json` embeds `mk14_extended_magazine`;
    // `scar_l.json` embeds `extdm+b` alongside their separate attachment part files).
    let strip_group_name: Option<&str> = if name == "tac:fn_fal" || name.ends_with("/fn_fal.json") {
        Some("fn_fal_tactical_stock")
    } else if name == "tac:mk14" || name.ends_with("/mk14.json") {
        Some("mk14_extended_magazine")
    } else if name == "tac:scar_l" || name.ends_with("/scar_l.json") {
        Some("extdm+b")
    } else {
        None
    };
    let mut skip_indices: std::collections::HashSet<usize> = std::collections::HashSet::new();
    if let Some(bad_group) = strip_group_name
        && let Some(groups) = v.get("groups").and_then(Value::as_array)
    {
        fn collect_group_indices(val: &Value, out: &mut std::collections::HashSet<usize>) {
            if let Some(i) = val.as_u64() {
                out.insert(i as usize);
            } else if let Some(children) = val.get("children").and_then(Value::as_array) {
                for c in children {
                    collect_group_indices(c, out);
                }
            }
        }
        for gr in groups {
            if gr
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|gn| gn == bad_group)
            {
                collect_group_indices(gr, &mut skip_indices);
            }
        }
    }

    let mut cuboids = Vec::new();
    if let Some(elements) = v.get("elements").and_then(Value::as_array) {
        cuboids.reserve(elements.len());
        for (el_idx, el) in elements.iter().enumerate() {
            if skip_indices.contains(&el_idx) {
                continue;
            }
            let from = read_vec3_arr(el.get("from"), Vec3::ZERO);
            let to = read_vec3_arr(el.get("to"), Vec3::ZERO);

            let (pivot, rotation_deg) = if let Some(rot) = el.get("rotation") {
                let origin = read_vec3_arr(rot.get("origin"), Vec3::ZERO);
                let angle = rot.get("angle").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let rot_vec = match rot.get("axis").and_then(Value::as_str) {
                    Some("x") => Vec3::new(angle, 0.0, 0.0),
                    Some("y") => Vec3::new(0.0, angle, 0.0),
                    Some("z") => Vec3::new(0.0, 0.0, angle),
                    _ => Vec3::ZERO,
                };
                (origin, rot_vec)
            } else {
                (Vec3::ZERO, Vec3::ZERO)
            };

            let mut faces = [FaceUv::NONE; 6];
            if let Some(fobj) = el.get("faces").and_then(Value::as_object) {
                let mapping = [
                    ("north", FaceDir::North),
                    ("east", FaceDir::East),
                    ("south", FaceDir::South),
                    ("west", FaceDir::West),
                    ("up", FaceDir::Up),
                    ("down", FaceDir::Down),
                ];
                for (fname, dir) in mapping {
                    if let Some(f) = fobj.get(fname).and_then(Value::as_object) {
                        let tex_idx = f
                            .get("texture")
                            .and_then(Value::as_str)
                            .and_then(|t| tex_key_to_idx.get(t).copied())
                            .unwrap_or(0);
                        let uv = f.get("uv").and_then(Value::as_array);
                        let (u0, v0, u1, v1) = if let Some(a) = uv
                            && a.len() >= 4
                        {
                            // Minecraft item model UVs are always in 0..16 space.
                            (
                                a[0].as_f64().unwrap_or(0.0) as f32 / 16.0,
                                a[1].as_f64().unwrap_or(0.0) as f32 / 16.0,
                                a[2].as_f64().unwrap_or(16.0) as f32 / 16.0,
                                a[3].as_f64().unwrap_or(16.0) as f32 / 16.0,
                            )
                        } else {
                            (0.0, 0.0, 1.0, 1.0)
                        };
                        let rot = f.get("rotation").and_then(Value::as_u64).unwrap_or(0) as u16;
                        faces[dir as usize] = FaceUv {
                            u0,
                            v0,
                            u1,
                            v1,
                            texture_index: tex_idx,
                            rotation_deg: rot,
                        };
                    }
                }
            }

            cuboids.push(Cuboid {
                from,
                to,
                pivot,
                rotation_deg,
                inflate: 0.0,
                faces,
            });
        }
    }

    let cube_count = cuboids.len() as u32;
    let root_bone = Bone {
        name: name.to_string(),
        parent: None,
        pivot: Vec3::new(8.0, 8.0, 8.0),
        bind_rotation_deg: Vec3::ZERO,
        bind_translation: Vec3::ZERO,
        cube_start: 0,
        cube_count,
    };

    Ok(ModelGeometry {
        name: name.to_string(),
        texture_size: tex_size,
        textures: textures.into_boxed_slice(),
        bones: vec![root_bone].into_boxed_slice(),
        cuboids: cuboids.into_boxed_slice(),
    })
}

/// Parse a Blockbench-exported glTF 2.0 animation file (`assets/tac/animations/*.gltf`)
/// into our unified `AnimationClip`.
pub fn parse_gltf_animation(fallback_name: &str, bytes: &[u8]) -> Result<AnimationClip, String> {
    let v: Value = json::from_slice(bytes)
        .map_err(|e| format!("invalid gltf animation {fallback_name}: {e}"))?;

    // Decode embedded base64 data-URI buffers.
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    if let Some(bufs) = v.get("buffers").and_then(Value::as_array) {
        for b in bufs {
            if let Some(uri) = b.get("uri").and_then(Value::as_str)
                && let Some((_, b64)) = uri.split_once(";base64,")
            {
                buffers.push(decode_base64(b64)?);
            } else {
                buffers.push(Vec::new());
            }
        }
    }

    let buffer_views = v
        .get("bufferViews")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let accessors = v
        .get("accessors")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let nodes = v
        .get("nodes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let Some(anim) = v
        .get("animations")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    else {
        return Ok(AnimationClip {
            name: fallback_name.to_string(),
            duration: 0.0,
            looping: false,
            tracks: Box::new([]),
            nodes: Box::new([]),
            role_nodes: Default::default(),
            sound_cues: Box::new([]),
        });
    };

    let name = anim
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(fallback_name)
        .to_string();
    let samplers = anim
        .get("samplers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let channels = anim
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut per_node: HashMap<usize, (Vec<Vec3Keyframe>, Vec<QuatKeyframe>, Vec<Vec3Keyframe>)> =
        HashMap::new();
    let mut duration: f32 = 0.0;

    for ch in channels {
        let Some(sampler_idx) = ch.get("sampler").and_then(Value::as_u64).map(|x| x as usize)
        else {
            continue;
        };
        let Some(target) = ch.get("target") else {
            continue;
        };
        let Some(node_idx) = target
            .get("node")
            .and_then(Value::as_u64)
            .map(|x| x as usize)
        else {
            continue;
        };
        let Some(path) = target.get("path").and_then(Value::as_str) else {
            continue;
        };
        let Some(sampler) = samplers.get(sampler_idx) else {
            continue;
        };
        let Some(in_acc) = sampler
            .get("input")
            .and_then(Value::as_u64)
            .map(|x| x as usize)
        else {
            continue;
        };
        let Some(out_acc) = sampler
            .get("output")
            .and_then(Value::as_u64)
            .map(|x| x as usize)
        else {
            continue;
        };

        let interp_str = sampler.get("interpolation").and_then(Value::as_str);
        let is_cubic = interp_str == Some("CUBICSPLINE");
        let interp = match interp_str {
            Some("STEP") => Interp::Step,
            _ => Interp::Linear,
        };

        let times = read_accessor_f32(in_acc, accessors, buffer_views, &buffers);
        let values = read_accessor_f32(out_acc, accessors, buffer_views, &buffers);
        if let Some(&t_max) = times.last() {
            duration = duration.max(t_max);
        }

        let entry = per_node.entry(node_idx).or_default();
        match path {
            "translation" => {
                // CUBICSPLINE packs `[in_tangent(3), value(3), out_tangent(3)]` per keyframe (stride 9, offset +3).
                let (stride, val_off) = if is_cubic { (9, 3) } else { (3, 0) };
                for (i, &t) in times.iter().enumerate() {
                    let base = i * stride + val_off;
                    if base + 2 < values.len() {
                        entry.0.push(Vec3Keyframe {
                            time: t,
                            value: Vec3::new(values[base], values[base + 1], values[base + 2]),
                            interp,
                        });
                    }
                }
            }
            "rotation" => {
                // CUBICSPLINE packs `[in_tangent(4), value(4), out_tangent(4)]` per keyframe (stride 12, offset +4).
                let (stride, val_off) = if is_cubic { (12, 4) } else { (4, 0) };
                for (i, &t) in times.iter().enumerate() {
                    let base = i * stride + val_off;
                    if base + 3 < values.len() {
                        entry.1.push(QuatKeyframe {
                            time: t,
                            value: Quat::from_xyzw(
                                values[base],
                                values[base + 1],
                                values[base + 2],
                                values[base + 3],
                            )
                            .normalize(),
                            interp,
                        });
                    }
                }
            }
            "scale" => {
                let (stride, val_off) = if is_cubic { (9, 3) } else { (3, 0) };
                for (i, &t) in times.iter().enumerate() {
                    let base = i * stride + val_off;
                    if base + 2 < values.len() {
                        entry.2.push(Vec3Keyframe {
                            time: t,
                            value: Vec3::new(values[base], values[base + 1], values[base + 2]),
                            interp,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    let mut tracks = Vec::with_capacity(per_node.len());
    let mut node_to_track: HashMap<usize, u16> = HashMap::with_capacity(per_node.len());
    for (node_idx, (mut trans, mut rots, mut scales)) in per_node {
        trans.sort_by(|a, b| a.time.total_cmp(&b.time));
        rots.sort_by(|a, b| a.time.total_cmp(&b.time));
        scales.sort_by(|a, b| a.time.total_cmp(&b.time));
        let bone_name = nodes
            .get(node_idx)
            .and_then(|n| n.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("node_{node_idx}"));
        let rotation = if rots.is_empty() {
            RotationTrack::Empty
        } else {
            RotationTrack::Quat(rots.into_boxed_slice())
        };
        let t_idx = tracks.len() as u16;
        node_to_track.insert(node_idx, t_idx);
        tracks.push(BoneTrack {
            bone_name,
            translation: trans.into_boxed_slice(),
            rotation,
            scale: scales.into_boxed_slice(),
        });
    }

    // Build parent map from glTF `nodes[i].children` so we can evaluate full bone chains.
    let mut parent_of: Vec<Option<u16>> = vec![None; nodes.len()];
    for (p_idx, n) in nodes.iter().enumerate() {
        if let Some(children) = n.get("children").and_then(Value::as_array) {
            for c in children {
                if let Some(c_idx) = c.as_u64().map(|x| x as usize)
                    && c_idx < parent_of.len()
                {
                    parent_of[c_idx] = Some(p_idx as u16);
                }
            }
        }
    }

    let mut anim_nodes = Vec::with_capacity(nodes.len());
    for (idx, n) in nodes.iter().enumerate() {
        let node_name = n
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let (rest_scale, rest_rotation, rest_translation) = if let Some(mat_arr) =
            n.get("matrix").and_then(Value::as_array).filter(|a| a.len() >= 16)
        {
            let mut cols = [0.0f32; 16];
            for (ci, slot) in cols.iter_mut().enumerate() {
                *slot = mat_arr[ci].as_f64().unwrap_or(0.0) as f32;
            }
            glam::Mat4::from_cols_array(&cols).to_scale_rotation_translation()
        } else {
            let rt = read_vec3_arr(n.get("translation"), Vec3::ZERO);
            let rs = read_vec3_arr(n.get("scale"), Vec3::ONE);
            let rr = n
                .get("rotation")
                .and_then(Value::as_array)
                .filter(|a| a.len() >= 4)
                .map(|a| {
                    Quat::from_xyzw(
                        a[0].as_f64().unwrap_or(0.0) as f32,
                        a[1].as_f64().unwrap_or(0.0) as f32,
                        a[2].as_f64().unwrap_or(0.0) as f32,
                        a[3].as_f64().unwrap_or(1.0) as f32,
                    )
                    .normalize()
                })
                .unwrap_or(Quat::IDENTITY);
            (rs, rr, rt)
        };
        anim_nodes.push(AnimNode {
            name: node_name,
            parent: parent_of[idx],
            rest_translation,
            rest_rotation,
            rest_scale,
            track_idx: node_to_track.get(&idx).copied(),
        });
    }

    let role_nodes = AnimationClip::build_role_map(&anim_nodes);
    Ok(AnimationClip {
        name,
        duration,
        looping: false,
        tracks: tracks.into_boxed_slice(),
        nodes: anim_nodes.into_boxed_slice(),
        role_nodes,
        sound_cues: Box::new([]),
    })
}

fn read_accessor_f32(
    accessor_idx: usize,
    accessors: &[Value],
    buffer_views: &[Value],
    buffers: &[Vec<u8>],
) -> Vec<f32> {
    let Some(acc) = accessors.get(accessor_idx) else {
        return Vec::new();
    };
    // Only f32 (componentType 5126) is used for animation timestamps/transforms.
    if acc.get("componentType").and_then(Value::as_u64) != Some(5126) {
        return Vec::new();
    }
    let count = acc.get("count").and_then(Value::as_u64).unwrap_or(0) as usize;
    let comps = match acc.get("type").and_then(Value::as_str) {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        _ => return Vec::new(),
    };
    let Some(bv_idx) = acc
        .get("bufferView")
        .and_then(Value::as_u64)
        .map(|x| x as usize)
    else {
        return Vec::new();
    };
    let Some(bv) = buffer_views.get(bv_idx) else {
        return Vec::new();
    };
    let buf_idx = bv.get("buffer").and_then(Value::as_u64).unwrap_or(0) as usize;
    let Some(buf) = buffers.get(buf_idx) else {
        return Vec::new();
    };
    let bv_offset = bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let acc_offset = acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let elem_bytes = comps * 4;
    let stride = bv
        .get("byteStride")
        .and_then(Value::as_u64)
        .map(|s| s as usize)
        .unwrap_or(elem_bytes);

    let start = bv_offset + acc_offset;
    let mut out = Vec::with_capacity(count * comps);
    for i in 0..count {
        let base = start + i * stride;
        if base + elem_bytes > buf.len() {
            break;
        }
        for c in 0..comps {
            let off = base + c * 4;
            let bytes = [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]];
            out.push(f32::from_le_bytes(bytes));
        }
    }
    out
}

/// Fast zero-dependency RFC 4648 base64 decoder for embedded glTF buffers.
fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for &b in bytes {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return Err(format!("invalid base64 byte: {b}")),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[inline]
fn f32_at(obj: Option<&Value>, key: &str, default: f32) -> f32 {
    obj.and_then(|o| o.get(key))
        .and_then(Value::as_f64)
        .map(|x| x as f32)
        .unwrap_or(default)
}

#[inline]
fn u64_at(obj: Option<&Value>, key: &str, default: u64) -> u64 {
    obj.and_then(|o| o.get(key))
        .and_then(Value::as_u64)
        .unwrap_or(default)
}

#[inline]
fn str_at(obj: Option<&Value>, key: &str) -> Option<String> {
    obj.and_then(|o| o.get(key))
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[inline]
fn read_vec3_arr(val: Option<&Value>, default: Vec3) -> Vec3 {
    let Some(arr) = val.and_then(Value::as_array) else {
        return default;
    };
    if arr.len() < 3 {
        return default;
    }
    Vec3::new(
        arr[0].as_f64().unwrap_or(default.x as f64) as f32,
        arr[1].as_f64().unwrap_or(default.y as f64) as f32,
        arr[2].as_f64().unwrap_or(default.z as f64) as f32,
    )
}

fn infer_category(
    name: &str,
    fire: &FireStats,
    ballistics: &Ballistics,
    reload: &ReloadSpec,
) -> String {
    if ballistics.pellets > 1
        || name.contains("shotgun")
        || name.contains("aa_12")
        || name.contains("aa12")
        || name.contains("m870")
        || name.contains("m1014")
        || name.contains("db_short")
    {
        "shotgun".to_string()
    } else if name == "m249"
        || name == "m60"
        || name == "dp28"
        || name == "rpk"
        || name.contains("mg3")
        || name.contains("mg42")
        || (reload.mag_capacity >= 45 && fire.modes.contains(super::weapon::FireMode::Auto))
    {
        "mg".to_string()
    } else if name.contains("awp")
        || name.contains("sniper")
        || name == "m24"
        || name.starts_with("m24_")
        || name.contains("m82")
        || name.contains("mrad")
    {
        "sniper".to_string()
    } else if name.contains("glock")
        || name.contains("deagle")
        || name.contains("pistol")
        || name.contains("cz75")
        || name.contains("python")
        || name.contains("m1911")
        || name.contains("m92fs")
        || name.contains("mk23")
        || name.contains("sti2011")
        || name.contains("tti_g34")
        || name.contains("timeless_50")
    {
        "pistol".to_string()
    } else if name.contains("mp5")
        || name.contains("mp7")
        || name.contains("mp9")
        || name.contains("vector")
        || name.contains("uzi")
        || name.contains("p90")
        || name.contains("tec_9")
        || name.contains("udp_9")
        || name.contains("m1a1_smg")
    {
        "smg".to_string()
    } else {
        "rifle".to_string()
    }
}

fn prettify_name(id: &str) -> String {
    id.split('_')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
