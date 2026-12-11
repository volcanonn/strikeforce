//! Performant parser for Bedrock `.geo.json` models and `.animation.json` clips
//! (used by Timeless and Classics Zero / TaCZ gunpacks).
//!
//! Supports both Bedrock geometry format `1.12.0+` (`"minecraft:geometry": [...]`)
//! and legacy `1.8.0` (`"geometry.*": {...}`), topologically sorting bones so
//! `parent < child` for zero-recursion per-frame pose evaluation.

use std::collections::HashMap;

use glam::Vec3;
use super::json::{self, Value};

use super::model::{
    AnimationClip, Bone, BoneTrack, Cuboid, FaceDir, FaceUv, Interp, ModelGeometry, RotationTrack,
    SoundCue, Vec3Keyframe,
};

/// Parse a Bedrock `.geo.json` payload into a flat, topologically sorted `ModelGeometry`.
pub fn parse_bedrock_geometry(
    bytes: &[u8],
    default_texture: Option<&str>,
) -> Result<ModelGeometry, String> {
    let root: Value =
        json::from_slice(bytes).map_err(|e| format!("invalid bedrock geo json: {e}"))?;

    // Locate the geometry object (1.12.0+ array vs 1.8.0 keyed object).
    let (name, tex_w, tex_h, raw_bones) = if let Some(arr) =
        root.get("minecraft:geometry").and_then(Value::as_array)
    {
        let geo = arr
            .first()
            .ok_or_else(|| "empty minecraft:geometry array".to_string())?;
        let desc = geo.get("description");
        let name = desc
            .and_then(|d| d.get("identifier"))
            .and_then(Value::as_str)
            .unwrap_or("geometry.unknown")
            .to_string();
        let tex_w = desc
            .and_then(|d| d.get("texture_width"))
            .and_then(Value::as_u64)
            .unwrap_or(64) as u16;
        let tex_h = desc
            .and_then(|d| d.get("texture_height"))
            .and_then(Value::as_u64)
            .unwrap_or(64) as u16;
        let bones = geo
            .get("bones")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing bones array in minecraft:geometry".to_string())?;
        (name, tex_w, tex_h, bones)
    } else if let Some(obj) = root.as_object() {
        let (key, geo) = obj
            .iter()
            .find(|(k, _)| k.starts_with("geometry."))
            .ok_or_else(|| "no geometry.* or minecraft:geometry entry found".to_string())?;
        let tex_w = geo
            .get("texturewidth")
            .and_then(Value::as_u64)
            .unwrap_or(64) as u16;
        let tex_h = geo
            .get("textureheight")
            .and_then(Value::as_u64)
            .unwrap_or(64) as u16;
        let bones = geo
            .get("bones")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing bones array in legacy geometry".to_string())?;
        (key.clone(), tex_w, tex_h, bones)
    } else {
        return Err("bedrock geo root is not a JSON object".to_string());
    };

    let tw = (tex_w.max(1)) as f32;
    let th = (tex_h.max(1)) as f32;

    // First pass: collect raw bone descriptors and name -> raw index.
    struct RawBone<'a> {
        name: String,
        parent: Option<String>,
        pivot: Vec3,
        rotation: Vec3,
        cubes: Option<&'a Vec<Value>>,
    }

    let mut raw_list = Vec::with_capacity(raw_bones.len());
    let mut name_to_raw: HashMap<&str, usize> = HashMap::with_capacity(raw_bones.len());

    for b in raw_bones {
        let bname = b
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let parent = b.get("parent").and_then(Value::as_str).map(str::to_string);
        let pivot = read_vec3(b.get("pivot"), Vec3::ZERO);
        let rotation = read_vec3(b.get("rotation"), Vec3::ZERO);
        let cubes = b.get("cubes").and_then(Value::as_array);
        raw_list.push(RawBone {
            name: bname,
            parent,
            pivot,
            rotation,
            cubes,
        });
    }
    for (idx, rb) in raw_list.iter().enumerate() {
        name_to_raw.insert(rb.name.as_str(), idx);
    }

    // Topological sort so every parent appears strictly before its children.
    let mut order = Vec::with_capacity(raw_list.len());
    let mut state = vec![0u8; raw_list.len()]; // 0 = unvisited, 1 = visiting, 2 = done

    fn visit(
        idx: usize,
        raw_list: &[RawBone<'_>],
        name_to_raw: &HashMap<&str, usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
    ) {
        if state[idx] != 0 {
            return;
        }
        state[idx] = 1;
        if let Some(p_name) = raw_list[idx].parent.as_deref()
            && let Some(&p_idx) = name_to_raw.get(p_name)
        {
            visit(p_idx, raw_list, name_to_raw, state, order);
        }
        state[idx] = 2;
        order.push(idx);
    }

    for i in 0..raw_list.len() {
        visit(i, &raw_list, &name_to_raw, &mut state, &mut order);
    }

    let mut raw_to_sorted = vec![0u16; raw_list.len()];
    for (sorted_idx, &raw_idx) in order.iter().enumerate() {
        raw_to_sorted[raw_idx] = sorted_idx as u16;
    }

    let mut bones = Vec::with_capacity(order.len());
    let mut cuboids = Vec::new();

    for &raw_idx in &order {
        let rb = &raw_list[raw_idx];
        let parent = rb
            .parent
            .as_deref()
            .and_then(|p| name_to_raw.get(p).copied())
            .map(|p_raw| raw_to_sorted[p_raw]);

        let cube_start = cuboids.len() as u32;
        if let Some(cubes) = rb.cubes {
            for c in cubes {
                let origin = read_vec3(c.get("origin"), Vec3::ZERO);
                let size = read_vec3(c.get("size"), Vec3::ZERO);
                let inflate = c.get("inflate").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let pivot = read_vec3(c.get("pivot"), rb.pivot);
                let rotation_deg = read_vec3(c.get("rotation"), Vec3::ZERO);
                let faces = parse_bedrock_uv(c.get("uv"), size, tw, th);
                cuboids.push(Cuboid {
                    from: origin,
                    to: origin + size,
                    pivot,
                    rotation_deg,
                    inflate,
                    faces,
                });
            }
        }
        let cube_count = cuboids.len() as u32 - cube_start;

        bones.push(Bone {
            name: rb.name.clone(),
            parent,
            pivot: rb.pivot,
            bind_rotation_deg: rb.rotation,
            bind_translation: Vec3::ZERO,
            cube_start,
            cube_count,
        });
    }

    let textures: Box<[String]> = match default_texture {
        Some(t) => vec![t.to_string()].into_boxed_slice(),
        None => Box::new([]),
    };

    Ok(ModelGeometry {
        name,
        texture_size: [tex_w, tex_h],
        textures,
        bones: bones.into_boxed_slice(),
        cuboids: cuboids.into_boxed_slice(),
    })
}

/// Parse all animation clips inside a Bedrock `.animation.json` file.
pub fn parse_bedrock_animations(bytes: &[u8]) -> Result<Vec<AnimationClip>, String> {
    let root: Value = json::from_slice(bytes)
        .map_err(|e| format!("invalid bedrock animation json: {e}"))?;

    let anims = root
        .get("animations")
        .and_then(Value::as_object)
        .ok_or_else(|| "missing animations map in bedrock animation json".to_string())?;

    let mut out = Vec::with_capacity(anims.len());
    for (name, anim) in anims {
        let mut duration = anim
            .get("animation_length")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let looping = match anim.get("loop") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
            _ => false,
        };

        let mut tracks = Vec::new();
        if let Some(bones) = anim.get("bones").and_then(Value::as_object) {
            tracks.reserve(bones.len());
            for (bone_name, bone_val) in bones {
                let translation = parse_bedrock_channel(bone_val.get("position"));
                let rotation_keys = parse_bedrock_channel(bone_val.get("rotation"));
                let scale = parse_bedrock_channel(bone_val.get("scale"));

                if let Some(k) = translation.last() {
                    duration = duration.max(k.time);
                }
                if let Some(k) = rotation_keys.last() {
                    duration = duration.max(k.time);
                }
                if let Some(k) = scale.last() {
                    duration = duration.max(k.time);
                }

                let rotation = if rotation_keys.is_empty() {
                    RotationTrack::Empty
                } else {
                    RotationTrack::EulerDeg(rotation_keys.into_boxed_slice())
                };

                tracks.push(BoneTrack {
                    bone_name: bone_name.clone(),
                    translation: translation.into_boxed_slice(),
                    rotation,
                    scale: scale.into_boxed_slice(),
                });
            }
        }

        let mut sound_cues = Vec::new();
        if let Some(sounds) = anim.get("sound_effects").and_then(Value::as_object) {
            for (t_str, s_val) in sounds {
                if let Ok(time) = t_str.parse::<f32>()
                    && let Some(effect) = s_val.get("effect").and_then(Value::as_str)
                {
                    sound_cues.push(SoundCue {
                        time,
                        effect: effect.to_string(),
                    });
                }
            }
            sound_cues.sort_by(|a, b| a.time.total_cmp(&b.time));
        }

        out.push(AnimationClip {
            name: name.clone(),
            duration,
            looping,
            tracks: tracks.into_boxed_slice(),
            nodes: Box::new([]),
            role_nodes: Default::default(),
            sound_cues: sound_cues.into_boxed_slice(),
        });
    }

    Ok(out)
}

fn parse_bedrock_channel(val: Option<&Value>) -> Vec<Vec3Keyframe> {
    let Some(val) = val else {
        return Vec::new();
    };
    // Constant single vector `[x, y, z]`
    if let Some(arr) = val.as_array() {
        if arr.len() == 3 {
            return vec![Vec3Keyframe {
                time: 0.0,
                value: read_vec3(Some(val), Vec3::ZERO),
                interp: Interp::Linear,
            }];
        }
        return Vec::new();
    }
    // Timed keyframe map `{ "0.0": [...], "0.25": { "post": [...], "lerp_mode": "catmullrom" } }`
    let Some(obj) = val.as_object() else {
        return Vec::new();
    };
    let mut keys = Vec::with_capacity(obj.len());
    for (t_str, kf) in obj {
        let Ok(time) = t_str.parse::<f32>() else {
            continue;
        };
        let (value, interp) = if kf.is_array() {
            (read_vec3(Some(kf), Vec3::ZERO), Interp::Linear)
        } else if let Some(kobj) = kf.as_object() {
            let v = kobj
                .get("post")
                .or_else(|| kobj.get("vector"))
                .or_else(|| kobj.get("pre"));
            let interp = match kobj.get("lerp_mode").and_then(Value::as_str) {
                Some("catmullrom") => Interp::CatmullRom,
                Some("step") => Interp::Step,
                _ => Interp::Linear,
            };
            (read_vec3(v, Vec3::ZERO), interp)
        } else {
            continue;
        };
        keys.push(Vec3Keyframe {
            time,
            value,
            interp,
        });
    }
    keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    keys
}

fn parse_bedrock_uv(uv: Option<&Value>, size: Vec3, tw: f32, th: f32) -> [FaceUv; 6] {
    let Some(uv) = uv else {
        return [FaceUv::NONE; 6];
    };
    // Box UV `[u, v]`
    if let Some(arr) = uv.as_array()
        && arr.len() >= 2
    {
        let u = arr[0].as_f64().unwrap_or(0.0) as f32;
        let v = arr[1].as_f64().unwrap_or(0.0) as f32;
        let (dx, dy, dz) = (size.x.abs(), size.y.abs(), size.z.abs());
        let rect = |x: f32, y: f32, w: f32, h: f32| FaceUv {
            u0: x / tw,
            v0: y / th,
            u1: (x + w) / tw,
            v1: (y + h) / th,
            texture_index: 0,
            rotation_deg: 0,
        };
        let mut faces = [FaceUv::NONE; 6];
        faces[FaceDir::North as usize] = rect(u + dz, v + dz, dx, dy);
        faces[FaceDir::East as usize] = rect(u, v + dz, dz, dy);
        faces[FaceDir::South as usize] = rect(u + dz + dx + dz, v + dz, dx, dy);
        faces[FaceDir::West as usize] = rect(u + dz + dx, v + dz, dz, dy);
        faces[FaceDir::Up as usize] = rect(u + dz, v, dx, dz);
        faces[FaceDir::Down as usize] = rect(u + dz + dx, v, dx, dz);
        return faces;
    }
    // Per-face UV map `{ "north": { "uv": [u, v], "uv_size": [w, h] }, ... }`
    let mut faces = [FaceUv::NONE; 6];
    if let Some(obj) = uv.as_object() {
        let mapping = [
            ("north", FaceDir::North),
            ("east", FaceDir::East),
            ("south", FaceDir::South),
            ("west", FaceDir::West),
            ("up", FaceDir::Up),
            ("down", FaceDir::Down),
        ];
        for (name, dir) in mapping {
            if let Some(f) = obj.get(name).and_then(Value::as_object) {
                let u = f
                    .get("uv")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                let v = f
                    .get("uv")
                    .and_then(Value::as_array)
                    .and_then(|a| a.get(1))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                let w = f
                    .get("uv_size")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                let h = f
                    .get("uv_size")
                    .and_then(Value::as_array)
                    .and_then(|a| a.get(1))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32;
                faces[dir as usize] = FaceUv {
                    u0: u / tw,
                    v0: v / th,
                    u1: (u + w) / tw,
                    v1: (v + h) / th,
                    texture_index: 0,
                    rotation_deg: 0,
                };
            }
        }
    }
    faces
}

#[inline]
fn read_vec3(val: Option<&Value>, default: Vec3) -> Vec3 {
    let Some(arr) = val.and_then(Value::as_array) else {
        return default;
    };
    if arr.len() < 3 {
        return default;
    }
    Vec3::new(
        read_f32(&arr[0], default.x),
        read_f32(&arr[1], default.y),
        read_f32(&arr[2], default.z),
    )
}

#[inline]
fn read_f32(v: &Value, default: f32) -> f32 {
    if let Some(n) = v.as_f64() {
        n as f32
    } else if let Some(s) = v.as_str() {
        s.parse::<f32>().unwrap_or(default)
    } else {
        default
    }
}
