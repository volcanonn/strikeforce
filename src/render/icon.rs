//! True 3D isometric (45° yaw, 28° downward pitch) textured gun icon renderer
//! for hotbar & Creative inventory slots.
//!
//! Lazily software-rasterizes each weapon's real 3D `ModelGeometry` and decoded PNG
//! textures into a Z-buffered 32×32 pixel buffer (0.5×0.5 GUI units per pixel),
//! boosts saturation & contrast so blacks stay deep black and wood/metal pop, adds
//! a 1px dark outline, and run-length encodes rows into cached `IconRect` spans.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use glam::{EulerRot, Mat3, Vec2, Vec3};
use mod_api::DrawContext;

use crate::pack::GunpackRegistry;
use crate::pack::model::{FaceDir, ModelGeometry};
use crate::pack::weapon::GunId;
use crate::render::mesh::decode_png_rgba;

const GRID: usize = 32;
const PX_SIZE: f32 = 16.0 / (GRID as f32);

#[derive(Clone, Copy)]
struct IconRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    argb: u32,
}

struct DecodedTex {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

impl DecodedTex {
    #[inline]
    fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let px = ((u.clamp(0.0, 0.9999) * self.w as f32) as u32).min(self.w.saturating_sub(1));
        let py = ((v.clamp(0.0, 0.9999) * self.h as f32) as u32).min(self.h.saturating_sub(1));
        let idx = ((py * self.w + px) * 4) as usize;
        if idx + 3 < self.rgba.len() {
            [
                self.rgba[idx],
                self.rgba[idx + 1],
                self.rgba[idx + 2],
                self.rgba[idx + 3],
            ]
        } else {
            [70, 74, 82, 255]
        }
    }
}

static ICON_CACHE: OnceLock<Mutex<HashMap<u32, Arc<[IconRect]>>>> = OnceLock::new();
static AMMO_ICON_CACHE: OnceLock<Mutex<HashMap<String, Arc<[IconRect]>>>> = OnceLock::new();

/// Draw a caliber's real gunpack PNG icon (or crisp procedural fallback) into a 16×16 GUI slot.
/// When `count > 1`, scales the icon slightly up-left so Minecraft's stack count number
/// in the bottom-right corner is never covered.
pub fn draw_ammo_slot_icon(
    draw: &mut dyn DrawContext,
    reg: &GunpackRegistry,
    ammo_key: &str,
    count: u32,
    slot_x: f32,
    slot_y: f32,
) {
    let cache = AMMO_ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let rects: Arc<[IconRect]> = {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.get(ammo_key) {
            Arc::clone(cached)
        } else {
            let built: Arc<[IconRect]> = Arc::from(build_ammo_icon(reg, ammo_key));
            guard.insert(ammo_key.to_string(), Arc::clone(&built));
            built
        }
    };

    let (scale, ox, oy) = if count > 1 {
        (0.72, 1.0, 0.5)
    } else {
        (1.0, 0.0, 0.0)
    };
    for r in rects.iter() {
        let x = slot_x + ox + r.x * scale;
        let y = slot_y + oy + r.y * scale;
        let w = (r.w * scale).max(0.75);
        let h = (r.h * scale).max(0.75);
        draw.fill([x, y, w, h], r.argb);
    }
}

fn build_ammo_icon(reg: &GunpackRegistry, ammo_key: &str) -> Box<[IconRect]> {
    if let Some(png_bytes) = reg.resolve_ammo_texture_bytes(ammo_key)
        && let Ok((w, h, rgba)) = decode_png_rgba(&png_bytes)
        && w > 0
        && h > 0
    {
        const AGRID: usize = 16;
        let mut buf = [0u32; AGRID * AGRID];
        for py in 0..AGRID {
            let sy = ((py as u32 * h) / AGRID as u32).min(h - 1);
            for px in 0..AGRID {
                let sx = ((px as u32 * w) / AGRID as u32).min(w - 1);
                let idx = ((sy * w + sx) * 4) as usize;
                if idx + 3 < rgba.len() && rgba[idx + 3] >= 48 {
                    buf[py * AGRID + px] =
                        shade_and_saturate(rgba[idx], rgba[idx + 1], rgba[idx + 2], 1.05);
                }
            }
        }
        let mut out = Vec::with_capacity(64);
        for y in 0..AGRID {
            let mut x = 0;
            while x < AGRID {
                let col = buf[y * AGRID + x];
                if col == 0 {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < AGRID && buf[y * AGRID + x] == col {
                    x += 1;
                }
                out.push(IconRect {
                    x: start as f32,
                    y: y as f32,
                    w: (x - start) as f32,
                    h: 1.0,
                    argb: col,
                });
            }
        }
        if !out.is_empty() {
            return out.into_boxed_slice();
        }
    }

    // Procedural fallback for custom packs without a 2D PNG (red shotgun shell, green RPG, or brass cartridge).
    let low = ammo_key.to_ascii_lowercase();
    let mut out = Vec::new();
    if low.contains("gauge") || low.contains("12g") || low.contains("shell") {
        // Red 12-gauge shotgun shell
        out.push(IconRect { x: 5.0, y: 2.0, w: 6.0, h: 12.0, argb: 0xDD0A_0C10 });
        out.push(IconRect { x: 6.0, y: 3.0, w: 4.0, h: 7.0, argb: 0xFFD4_2620 });
        out.push(IconRect { x: 6.0, y: 10.0, w: 4.0, h: 3.0, argb: 0xFFE8_BC48 });
        out.push(IconRect { x: 5.5, y: 12.5, w: 5.0, h: 1.5, argb: 0xFFD4_A634 });
    } else if low.contains("rpg") || low.contains("missile") || low.contains("grenade") {
        // Olive ordnance warhead
        out.push(IconRect { x: 6.0, y: 2.0, w: 4.0, h: 12.0, argb: 0xDD0A_0C10 });
        out.push(IconRect { x: 7.0, y: 2.0, w: 2.0, h: 2.0, argb: 0xFF6B_7D42 });
        out.push(IconRect { x: 6.0, y: 4.0, w: 4.0, h: 5.0, argb: 0xFF56_6934 });
        out.push(IconRect { x: 7.0, y: 9.0, w: 2.0, h: 5.0, argb: 0xFF8C_949A });
    } else {
        // Upright copper-jacketed brass cartridge
        out.push(IconRect { x: 5.5, y: 1.5, w: 5.0, h: 13.0, argb: 0xDD0A_0C10 });
        out.push(IconRect { x: 7.0, y: 2.0, w: 2.0, h: 2.0, argb: 0xFFDC_7E3A });
        out.push(IconRect { x: 6.5, y: 4.0, w: 3.0, h: 2.5, argb: 0xFFC8_6C2C });
        out.push(IconRect { x: 6.0, y: 6.5, w: 4.0, h: 6.0, argb: 0xFFE8_BC48 });
        out.push(IconRect { x: 5.5, y: 12.5, w: 5.0, h: 1.5, argb: 0xFFC8_9C32 });
    }
    out.into_boxed_slice()
}

/// Draw a gun's cached 3D isometric rendered icon into a 16×16 GUI slot at `(slot_x, slot_y)`.
pub fn draw_gun_slot_icon(
    draw: &mut dyn DrawContext,
    reg: &GunpackRegistry,
    gun_id: GunId,
    slot_x: f32,
    slot_y: f32,
) {
    let cache = ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let rects: Arc<[IconRect]> = {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.get(&gun_id.0) {
            Arc::clone(cached)
        } else {
            let built: Arc<[IconRect]> = Arc::from(build_isometric_gun_icon(reg, gun_id));
            guard.insert(gun_id.0, Arc::clone(&built));
            built
        }
    };

    for r in rects.iter() {
        draw.fill([slot_x + r.x, slot_y + r.y, r.w, r.h], r.argb);
    }
}

/// Draw a distinct, instantly recognizable 16x16 magazine icon for `strikeforce:magazine`
/// differentiated by `mag_style` (`rifle_ak`, `rifle_stanag`, `smg_stick`, `pistol`, `drum`, `box`, `sniper`)
/// plus a caliber-coded stripe so players can tell every magazine apart at a glance.
pub fn draw_mag_slot_icon(
    draw: &mut dyn DrawContext,
    mag_style: &str,
    ammo_key: &str,
    slot_x: f32,
    slot_y: f32,
) {
    let low = ammo_key.to_ascii_lowercase();
    let stripe = if low.contains("12g") || low.contains("gauge") || low.contains("shell") {
        0xFFD8_3228 // Red 12g
    } else if low.contains("762x39") || low.contains("545") {
        0xFFE6_8A2E // Warm orange AK
    } else if low.contains("762x51") || low.contains("308") || low.contains("762x54") {
        0xFFE8_C246 // Gold .308 / battle rifle
    } else if low.contains("556") {
        0xFF54_B868 // NATO green 5.56
    } else if low.contains("338") || low.contains("50bmg") {
        0xFFC8_50E8 // Precision purple
    } else if low.contains("45") {
        0xFF4A_A8E8 // Tactical cyan .45
    } else {
        0xFF68_90D8 // Steel blue 9mm / pistol
    };

    let outline = 0xEE10_1216;
    let steel = 0xFF3E_444E;
    let light = 0xFF68_707E;
    let brass = 0xFFE6_B844;
    let olive = 0xFF56_6B3A;
    let olive_hi = 0xFF74_8E52;

    // Keep all mag silhouettes inside y = 0..12 so Minecraft's native durability bar
    // at y = 13..15 is NEVER covered!
    let mut rect = |x: f32, y: f32, w: f32, h: f32, c: u32| {
        let sy = y * 0.78;
        let sh = (h * 0.78).max(0.75);
        draw.fill([slot_x + x, slot_y + sy, w, sh], c);
    };

    match mag_style {
        "rifle_ak" => {
            // Curved AK banana magazine
            rect(5.0, 1.0, 6.0, 4.0, outline);
            rect(6.0, 2.0, 4.0, 3.0, steel);
            rect(7.0, 1.0, 3.0, 1.5, brass);
            rect(4.0, 4.0, 6.0, 5.0, outline);
            rect(5.0, 5.0, 4.0, 4.0, steel);
            rect(5.0, 5.0, 1.5, 4.0, light);
            rect(3.0, 8.0, 6.0, 5.0, outline);
            rect(4.0, 9.0, 4.0, 4.0, steel);
            rect(4.0, 10.0, 4.0, 1.5, stripe);
            rect(2.0, 12.0, 6.0, 3.0, outline);
            rect(3.0, 13.0, 4.0, 1.5, light);
        }
        "drum" => {
            // Chunky AA-12 drum magazine with top feed tower
            rect(6.0, 1.0, 4.0, 4.0, outline);
            rect(7.0, 2.0, 2.0, 3.0, steel);
            rect(7.0, 1.5, 2.0, 1.0, stripe);
            rect(3.0, 4.0, 10.0, 10.0, outline);
            rect(2.0, 6.0, 12.0, 6.0, outline);
            rect(4.0, 5.0, 8.0, 8.0, steel);
            rect(3.0, 7.0, 10.0, 4.0, steel);
            rect(6.0, 7.0, 4.0, 4.0, light);
            rect(7.0, 8.0, 2.0, 2.0, stripe);
        }
        "box" => {
            // Heavy M249 SAW olive ammo box with brass feed belt on top
            rect(3.0, 2.0, 10.0, 2.5, brass);
            rect(2.0, 4.0, 12.0, 10.0, outline);
            rect(3.0, 5.0, 10.0, 8.0, olive);
            rect(3.0, 5.0, 10.0, 2.0, olive_hi);
            rect(4.0, 8.5, 8.0, 1.5, stripe);
            rect(6.0, 11.0, 4.0, 1.5, steel);
        }
        "smg_stick" => {
            // Long, slender SMG stick magazine
            rect(6.0, 1.0, 5.0, 14.0, outline);
            rect(7.0, 2.0, 3.0, 12.0, steel);
            rect(7.0, 2.0, 1.0, 11.0, light);
            rect(7.0, 1.5, 2.5, 1.0, brass);
            rect(7.0, 8.0, 3.0, 2.0, stripe);
        }
        "pistol" => {
            // Compact angled pistol magazine with baseplate
            rect(6.0, 3.0, 5.0, 5.0, outline);
            rect(7.0, 4.0, 3.0, 4.0, steel);
            rect(7.0, 3.5, 2.5, 1.0, brass);
            rect(5.0, 7.0, 5.0, 6.0, outline);
            rect(6.0, 8.0, 3.0, 4.0, steel);
            rect(6.0, 9.0, 3.0, 1.5, stripe);
            rect(4.0, 12.0, 6.0, 2.5, outline);
            rect(5.0, 12.5, 4.0, 1.0, light);
        }
        "sniper" => {
            // Wide precision sniper box magazine with brass tip
            rect(4.0, 2.0, 8.0, 11.0, outline);
            rect(5.0, 3.0, 6.0, 9.0, steel);
            rect(5.0, 3.0, 2.0, 8.0, light);
            rect(5.5, 2.0, 5.0, 1.5, brass);
            rect(5.0, 8.0, 6.0, 2.0, stripe);
            rect(3.5, 12.0, 9.0, 2.0, outline);
        }
        _ => {
            // Tactical STANAG / AR rifle magazine (default)
            rect(5.0, 1.0, 6.0, 7.0, outline);
            rect(6.0, 2.0, 4.0, 6.0, steel);
            rect(6.0, 1.5, 3.5, 1.0, brass);
            rect(4.0, 7.0, 6.0, 7.0, outline);
            rect(5.0, 8.0, 4.0, 5.0, steel);
            rect(5.0, 8.0, 1.5, 5.0, light);
            rect(5.0, 10.0, 4.0, 1.5, stripe);
            rect(3.5, 13.0, 6.5, 2.0, outline);
        }
    }
}

#[derive(Clone, Copy)]
struct Tri3D {
    p: [Vec3; 3],
    uv: [Vec2; 3],
    normal: Vec3,
    tex_idx: usize,
}

fn build_isometric_gun_icon(reg: &GunpackRegistry, gun_id: GunId) -> Box<[IconRect]> {
    let Some(gun) = reg.gun(gun_id) else {
        return Box::new([]);
    };
    let Ok(geo) = reg.load_gun_model(gun_id) else {
        return Box::new([]);
    };
    if geo.cuboids.is_empty() {
        return Box::new([]);
    }

    // Decode all PNG textures referenced by this gun's body & default parts, deduplicated by texture ref!
    let mut textures: Vec<Option<DecodedTex>> = Vec::with_capacity(geo.textures.len());
    let mut tex_index_by_ref: HashMap<String, usize> = HashMap::new();
    let mut resolve_tex_idx = |tex_ref: &str| -> usize {
        if let Some(&idx) = tex_index_by_ref.get(tex_ref) {
            return idx;
        }
        let decoded = reg
            .resolve_texture_entry(gun.pack_index, tex_ref)
            .and_then(|entry| reg.read_pack_entry(gun.pack_index, &entry).ok())
            .and_then(|bytes| decode_png_rgba(&bytes).ok())
            .map(|(w, h, rgba)| DecodedTex { w, h, rgba });
        let idx = textures.len();
        textures.push(decoded);
        tex_index_by_ref.insert(tex_ref.to_string(), idx);
        idx
    };
    let body_tex_map: Vec<usize> = geo.textures.iter().map(|t| resolve_tex_idx(t)).collect();

    // 3D isometric camera: 45° yaw + 28° downward pitch, showing the gun's side, top rail, and muzzle.
    let cam_rot = Mat3::from_euler(
        EulerRot::XYZ,
        28.0_f32.to_radians(),
        -135.0_f32.to_radians(),
        0.0,
    );

    let mut tris = extract_rotated_triangles(&geo, cam_rot);
    for t in &mut tris {
        if let Some(&mapped) = body_tex_map.get(t.tex_idx) {
            t.tex_idx = mapped;
        }
    }
    // Also include default structural sub-models (front barrels, handguards, standard mags/stocks, carry handles)
    // so multi-part TaC guns like FN FAL, DB Short, M60, and M4 render complete silhouettes in inventory slots!
    for (part_name, part_path) in gun.assets.part_models.iter() {
        if !matches!(
            part_name.as_str(),
            "barrel"
                | "barrel_standard"
                | "hand_guard_default"
                | "bolt"
                | "slide"
                | "pump"
                | "handle"
                | "cap"
                | "mag"
                | "mag_standard"
                | "stock_default"
                | "muzzle_default"
                | "sight"
                | "carry"
                | "scope_default"
                | "rocket"
        ) {
            continue;
        }
        let Some(part_geo) = reg.load_standalone_model(gun.pack_index, part_path) else {
            continue;
        };
        let part_tex_map: Vec<usize> = part_geo.textures.iter().map(|t| resolve_tex_idx(t)).collect();
        for mut t in extract_rotated_triangles(&part_geo, cam_rot) {
            if let Some(&mapped) = part_tex_map.get(t.tex_idx) {
                t.tex_idx = mapped;
            }
            tris.push(t);
        }
    }
    if tris.is_empty() {
        return Box::new([]);
    }

    // Fit projected X/Y cleanly into the 32×32 icon buffer with a 2px margin for outline.
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for t in &tris {
        for v in t.p {
            min_x = min_x.min(v.x);
            max_x = max_x.max(v.x);
            min_y = min_y.min(v.y);
            max_y = max_y.max(v.y);
        }
    }

    let span_x = (max_x - min_x).max(0.5);
    let span_y = (max_y - min_y).max(0.5);
    let scale = 27.0 / span_x.max(span_y);
    let off_x = (GRID as f32 - span_x * scale) * 0.5 - min_x * scale;
    let off_y = (GRID as f32 - span_y * scale) * 0.5 + max_y * scale;

    let mut color_buf = [0u32; GRID * GRID];
    let mut depth_buf = [f32::NEG_INFINITY; GRID * GRID];
    let light_dir = Vec3::new(0.42, 0.78, 0.46).normalize();

    for tri in &tris {
        // Backface cull in view space (+Z points toward the camera).
        if tri.normal.z <= -0.05 {
            continue;
        }
        let s0 = Vec3::new(tri.p[0].x * scale + off_x, off_y - tri.p[0].y * scale, tri.p[0].z);
        let s1 = Vec3::new(tri.p[1].x * scale + off_x, off_y - tri.p[1].y * scale, tri.p[1].z);
        let s2 = Vec3::new(tri.p[2].x * scale + off_x, off_y - tri.p[2].y * scale, tri.p[2].z);

        let bmin_x = s0.x.min(s1.x).min(s2.x).floor().max(1.0) as usize;
        let bmax_x = s0.x.max(s1.x).max(s2.x).ceil().min((GRID - 2) as f32) as usize;
        let bmin_y = s0.y.min(s1.y).min(s2.y).floor().max(1.0) as usize;
        let bmax_y = s0.y.max(s1.y).max(s2.y).ceil().min((GRID - 2) as f32) as usize;
        if bmin_x > bmax_x || bmin_y > bmax_y {
            continue;
        }

        let denom = (s1.y - s2.y) * (s0.x - s2.x) + (s2.x - s1.x) * (s0.y - s2.y);
        if denom.abs() < 1e-5 {
            continue;
        }
        let inv_denom = 1.0 / denom;

        let ndl = tri.normal.dot(light_dir).max(0.0);
        let shade = (0.42 + ndl * 0.68).clamp(0.32, 1.12);
        let tex = textures.get(tri.tex_idx).and_then(Option::as_ref);

        for py in bmin_y..=bmax_y {
            let fy = py as f32 + 0.5;
            for px in bmin_x..=bmax_x {
                let fx = px as f32 + 0.5;
                let w0 = ((s1.y - s2.y) * (fx - s2.x) + (s2.x - s1.x) * (fy - s2.y)) * inv_denom;
                let w1 = ((s2.y - s0.y) * (fx - s2.x) + (s0.x - s2.x) * (fy - s2.y)) * inv_denom;
                let w2 = 1.0 - w0 - w1;
                if w0 < -0.02 || w1 < -0.02 || w2 < -0.02 {
                    continue;
                }
                let z = w0 * s0.z + w1 * s1.z + w2 * s2.z;
                let idx = py * GRID + px;
                if z <= depth_buf[idx] {
                    continue;
                }

                let rgba = if let Some(t) = tex {
                    let u = w0 * tri.uv[0].x + w1 * tri.uv[1].x + w2 * tri.uv[2].x;
                    let v = w0 * tri.uv[0].y + w1 * tri.uv[1].y + w2 * tri.uv[2].y;
                    t.sample(u, v)
                } else {
                    [72, 76, 84, 255]
                };
                if rgba[3] < 40 {
                    continue;
                }

                depth_buf[idx] = z;
                color_buf[idx] = shade_and_saturate(rgba[0], rgba[1], rgba[2], shade);
            }
        }
    }

    // Add a crisp 1px dark outline around the rendered gun so dark metal & bright stocks both pop.
    let mut final_buf = color_buf;
    for y in 1..(GRID - 1) {
        for x in 1..(GRID - 1) {
            let idx = y * GRID + x;
            if color_buf[idx] != 0 {
                continue;
            }
            let has_neighbor = color_buf[idx - 1] != 0
                || color_buf[idx + 1] != 0
                || color_buf[idx - GRID] != 0
                || color_buf[idx + GRID] != 0;
            if has_neighbor {
                final_buf[idx] = 0xD80A_0C10;
            }
        }
    }

    // Run-length encode horizontal spans per row for ultra-fast GUI rendering.
    let mut out = Vec::with_capacity(128);
    for y in 0..GRID {
        let mut x = 0;
        while x < GRID {
            let col = final_buf[y * GRID + x];
            if col == 0 {
                x += 1;
                continue;
            }
            let start = x;
            while x < GRID && final_buf[y * GRID + x] == col {
                x += 1;
            }
            out.push(IconRect {
                x: start as f32 * PX_SIZE,
                y: y as f32 * PX_SIZE,
                w: (x - start) as f32 * PX_SIZE,
                h: PX_SIZE,
                argb: col,
            });
        }
    }

    out.into_boxed_slice()
}

/// Deepen darks, boost color saturation, and apply crisp directional shading so icons pop.
#[inline]
fn shade_and_saturate(r: u8, g: u8, b: u8, shade: f32) -> u32 {
    // Rich contrast curve (gamma 1.35) so dark blacks stay rich dark black instead of washed-out gray.
    let mut rf = (r as f32 / 255.0).powf(1.35);
    let mut gf = (g as f32 / 255.0).powf(1.35);
    let mut bf = (b as f32 / 255.0).powf(1.35);

    // Saturation boost (1.45x around perceptual luminance).
    let luma = 0.299 * rf + 0.587 * gf + 0.114 * bf;
    rf = (luma + (rf - luma) * 1.45).clamp(0.0, 1.0);
    gf = (luma + (gf - luma) * 1.45).clamp(0.0, 1.0);
    bf = (luma + (bf - luma) * 1.45).clamp(0.0, 1.0);

    let ro = (rf * shade * 255.0).clamp(0.0, 255.0) as u32;
    let go = (gf * shade * 255.0).clamp(0.0, 255.0) as u32;
    let bo = (bf * shade * 255.0).clamp(0.0, 255.0) as u32;
    0xFF00_0000 | (ro << 16) | (go << 8) | bo
}

fn extract_rotated_triangles(geo: &ModelGeometry, cam_rot: Mat3) -> Vec<Tri3D> {
    let mut tris = Vec::with_capacity(geo.cuboids.len() * 12);

    for c in geo.cuboids.iter() {
        let lo = c.from.min(c.to) - Vec3::splat(c.inflate);
        let hi = c.from.max(c.to) + Vec3::splat(c.inflate);
        let local_rot = if c.rotation_deg.length_squared() > 1e-6 {
            Some(Mat3::from_euler(
                EulerRot::ZYX,
                c.rotation_deg.z.to_radians(),
                c.rotation_deg.y.to_radians(),
                c.rotation_deg.x.to_radians(),
            ))
        } else {
            None
        };

        let xform = |p: Vec3| -> Vec3 {
            let q = match local_rot {
                Some(r) => c.pivot + r * (p - c.pivot),
                None => p,
            };
            cam_rot * (q - Vec3::splat(8.0))
        };

        let face_specs: [(FaceDir, [Vec3; 4]); 6] = [
            (
                FaceDir::North,
                [
                    Vec3::new(hi.x, hi.y, lo.z),
                    Vec3::new(lo.x, hi.y, lo.z),
                    Vec3::new(lo.x, lo.y, lo.z),
                    Vec3::new(hi.x, lo.y, lo.z),
                ],
            ),
            (
                FaceDir::South,
                [
                    Vec3::new(lo.x, hi.y, hi.z),
                    Vec3::new(hi.x, hi.y, hi.z),
                    Vec3::new(hi.x, lo.y, hi.z),
                    Vec3::new(lo.x, lo.y, hi.z),
                ],
            ),
            (
                FaceDir::East,
                [
                    Vec3::new(hi.x, hi.y, hi.z),
                    Vec3::new(hi.x, hi.y, lo.z),
                    Vec3::new(hi.x, lo.y, lo.z),
                    Vec3::new(hi.x, lo.y, hi.z),
                ],
            ),
            (
                FaceDir::West,
                [
                    Vec3::new(lo.x, hi.y, lo.z),
                    Vec3::new(lo.x, hi.y, hi.z),
                    Vec3::new(lo.x, lo.y, hi.z),
                    Vec3::new(lo.x, lo.y, lo.z),
                ],
            ),
            (
                FaceDir::Up,
                [
                    Vec3::new(lo.x, hi.y, lo.z),
                    Vec3::new(hi.x, hi.y, lo.z),
                    Vec3::new(hi.x, hi.y, hi.z),
                    Vec3::new(lo.x, hi.y, hi.z),
                ],
            ),
            (
                FaceDir::Down,
                [
                    Vec3::new(lo.x, lo.y, hi.z),
                    Vec3::new(hi.x, lo.y, hi.z),
                    Vec3::new(hi.x, lo.y, lo.z),
                    Vec3::new(lo.x, lo.y, lo.z),
                ],
            ),
        ];

        for (dir, corners) in face_specs {
            let fuv = c.faces[dir as usize];
            if !fuv.is_visible() {
                continue;
            }
            let p = [
                xform(corners[0]),
                xform(corners[1]),
                xform(corners[2]),
                xform(corners[3]),
            ];
            let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
            let mut uvs = [
                Vec2::new(fuv.u0, fuv.v0),
                Vec2::new(fuv.u1, fuv.v0),
                Vec2::new(fuv.u1, fuv.v1),
                Vec2::new(fuv.u0, fuv.v1),
            ];
            let rot_steps = ((fuv.rotation_deg / 90) % 4) as usize;
            uvs.rotate_right(rot_steps);
            let tex_idx = fuv.texture_index as usize;
            tris.push(Tri3D {
                p: [p[0], p[1], p[2]],
                uv: [uvs[0], uvs[1], uvs[2]],
                normal,
                tex_idx,
            });
            tris.push(Tri3D {
                p: [p[0], p[2], p[3]],
                uv: [uvs[0], uvs[2], uvs[3]],
                normal,
                tex_idx,
            });
        }
    }

    tris
}
