//! Pure-CPU cuboid mesh baking and PNG decoding for the textured `wgpu` viewmodel renderer.

use glam::{EulerRot, Mat4, Vec3};

use crate::pack::model::{Cuboid, FaceDir, ModelGeometry};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GpuVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// Convert a slice of `#[repr(C)]` plain-old-data structs into raw bytes.
pub fn bytes_of_slice<T: Copy>(slice: &[T]) -> &[u8] {
    let ptr = slice.as_ptr() as *const u8;
    let len = std::mem::size_of_val(slice);
    // SAFETY: `T` is `#[repr(C)]` plain float arrays with no uninitialized padding.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Decode a PNG image (RGB, RGBA, Grayscale, Grayscale+Alpha, or Indexed) to 8-bit RGBA.
pub fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => {
            buf.truncate(info.buffer_size());
            buf
        }
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for px in raw.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for px in raw.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => return Err(format!("unsupported png color type: {other:?}")),
    };
    Ok((info.width, info.height, rgba))
}

/// One contiguous index range inside a baked mesh that shares a single texture.
#[derive(Clone, Debug)]
pub struct BakedSubmesh {
    pub index_start: u32,
    pub index_count: u32,
    pub texture_key: Option<String>,
}

/// Bake cuboids into CCW outward-facing triangles grouped by `face.texture_index`,
/// so multi-texture weapons (`m82a2`, `m249`, `vector45`, etc.) bind the exact right PNG
/// for every single face (eliminating invisible or white faces).
pub fn bake_geometry_multi(
    geo: &ModelGeometry,
    only_bone: Option<usize>,
    unit_scale: f32,
) -> (Vec<GpuVertex>, Vec<u32>, Vec<BakedSubmesh>) {
    let cuboids: &[Cuboid] = match only_bone {
        Some(idx) => {
            let b = &geo.bones[idx];
            let s = b.cube_start as usize;
            let e = (s + b.cube_count as usize).min(geo.cuboids.len());
            &geo.cuboids[s..e]
        }
        None => &geo.cuboids,
    };

    let num_tex = geo.textures.len().max(1);
    let mut bucket_verts: Vec<Vec<GpuVertex>> = vec![Vec::new(); num_tex];
    let mut bucket_indices: Vec<Vec<u32>> = vec![Vec::new(); num_tex];

    for c in cuboids {
        let inf = Vec3::splat(c.inflate);
        let a = c.from - inf;
        let b = c.to + inf;
        let min = a.min(b);
        let max = a.max(b);
        if (max - min).length_squared() < 1e-8 {
            continue;
        }

        let rot_mat = if c.rotation_deg.length_squared() > 1e-6 {
            let r = Mat4::from_euler(
                EulerRot::ZYX,
                c.rotation_deg.z.to_radians(),
                c.rotation_deg.y.to_radians(),
                c.rotation_deg.x.to_radians(),
            );
            Some(Mat4::from_translation(c.pivot) * r * Mat4::from_translation(-c.pivot))
        } else {
            None
        };

        for (dir, corners, normal) in box_face_specs(min, max) {
            let f = c.faces[dir as usize];
            if !f.is_visible() {
                continue;
            }
            let tidx = (f.texture_index as usize).min(num_tex - 1);
            let mut uvs = [
                [f.u0, f.v0],
                [f.u0, f.v1],
                [f.u1, f.v1],
                [f.u1, f.v0],
            ];
            let rot_steps = ((f.rotation_deg / 90) % 4) as usize;
            uvs.rotate_right(rot_steps);

            let verts = &mut bucket_verts[tidx];
            let indices = &mut bucket_indices[tidx];
            let base = verts.len() as u32;
            let n = match rot_mat {
                Some(m) => m.transform_vector3(normal).normalize_or_zero(),
                None => normal,
            };
            for i in 0..4 {
                let p = match rot_mat {
                    Some(m) => m.transform_point3(corners[i]),
                    None => corners[i],
                } * unit_scale;
                verts.push(GpuVertex {
                    pos: p.to_array(),
                    normal: n.to_array(),
                    uv: uvs[i],
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    // Merge buckets into one contiguous vertex buffer + index buffer with submesh slices.
    let mut all_verts = Vec::new();
    let mut all_indices = Vec::new();
    let mut submeshes = Vec::new();

    for tidx in 0..num_tex {
        if bucket_indices[tidx].is_empty() {
            continue;
        }
        let v_offset = all_verts.len() as u32;
        let idx_start = all_indices.len() as u32;
        all_verts.extend_from_slice(&bucket_verts[tidx]);
        for &idx in &bucket_indices[tidx] {
            all_indices.push(idx + v_offset);
        }
        let idx_count = all_indices.len() as u32 - idx_start;
        submeshes.push(BakedSubmesh {
            index_start: idx_start,
            index_count: idx_count,
            texture_key: geo.textures.get(tidx).cloned(),
        });
    }

    (all_verts, all_indices, submeshes)
}

/// Canonical 6-face `(FaceDir, corners, outward_normal)` layout for an axis-aligned box.
#[inline]
fn box_face_specs(min: Vec3, max: Vec3) -> [(FaceDir, [Vec3; 4], Vec3); 6] {
    [
        (
            FaceDir::North,
            [
                Vec3::new(max.x, max.y, min.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(min.x, max.y, min.z),
            ],
            Vec3::NEG_Z,
        ),
        (
            FaceDir::South,
            [
                Vec3::new(min.x, max.y, max.z),
                Vec3::new(min.x, min.y, max.z),
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(max.x, max.y, max.z),
            ],
            Vec3::Z,
        ),
        (
            FaceDir::West,
            [
                Vec3::new(min.x, max.y, min.z),
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(min.x, min.y, max.z),
                Vec3::new(min.x, max.y, max.z),
            ],
            Vec3::NEG_X,
        ),
        (
            FaceDir::East,
            [
                Vec3::new(max.x, max.y, max.z),
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(max.x, max.y, min.z),
            ],
            Vec3::X,
        ),
        (
            FaceDir::Up,
            [
                Vec3::new(min.x, max.y, min.z),
                Vec3::new(min.x, max.y, max.z),
                Vec3::new(max.x, max.y, max.z),
                Vec3::new(max.x, max.y, min.z),
            ],
            Vec3::Y,
        ),
        (
            FaceDir::Down,
            [
                Vec3::new(min.x, min.y, max.z),
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(max.x, min.y, max.z),
            ],
            Vec3::NEG_Y,
        ),
    ]
}

/// Append all 6 faces of an axis-aligned box with per-face UVs supplied by `uv_for_face`.
fn push_box_faces(
    verts: &mut Vec<GpuVertex>,
    indices: &mut Vec<u32>,
    min: Vec3,
    max: Vec3,
    uv_for_face: impl Fn(FaceDir) -> [[f32; 2]; 4],
) {
    for (dir, corners, normal) in box_face_specs(min, max) {
        let uvs = uv_for_face(dir);
        let base = verts.len() as u32;
        for i in 0..4 {
            verts.push(GpuVertex {
                pos: corners[i].to_array(),
                normal: normal.to_array(),
                uv: uvs[i],
            });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Bake a Minecraft-proportioned first-person arm mesh (`4x12x4` texels).
/// - `arm_side = 0`: centered around `(0, 0..12/16, 0)` (for held grenades & fallback poses).
/// - `arm_side = 1`: exact vanilla Minecraft `PlayerModel.rightArm` (`X=[-8,-4]/16, Y=[0,12]/16, Z=[-2,2]/16`)
///   matching TaC Classic's `RightHand` glTF node transforms.
/// - `arm_side = 2`: exact vanilla Minecraft `PlayerModel.leftArm` (`X=[+4,+8]/16, Y=[0,12]/16, Z=[-2,2]/16`)
///   matching TaC Classic's `LeftHand` glTF node transforms.
pub fn bake_mc_player_arm(arm_side: u8) -> (Vec<GpuVertex>, Vec<u32>) {
    let w = 4.0 / 16.0;
    let half_d = 2.0 / 16.0;
    let len = 12.0 / 16.0;
    let (x0, x1) = match arm_side {
        1 => (-4.0 / 16.0 - w, -4.0 / 16.0), // MC rightArm: PartPose.offset(-5,2,0) + addBox(-3,-2,-2,4,12,4)
        2 => (4.0 / 16.0, 4.0 / 16.0 + w),   // MC leftArm:  PartPose.offset(+5,2,0) + addBox(-1,-2,-2,4,12,4)
        _ => (-w * 0.5, w * 0.5),
    };
    let min = Vec3::new(x0, 0.0, -half_d);
    let max = Vec3::new(x1, len, half_d);

    // Note: in `PlayerModel` / TaC glTF arm space, `min.y` (0.0) is the shoulder/elbow (v=0.0 sleeve)
    // and `max.y` (12/16) is the gloved fist gripping the weapon (v=1.0 glove)!
    let mut verts = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    push_box_faces(&mut verts, &mut indices, min, max, |dir| match dir {
        FaceDir::Up => [[0.0, 0.85], [0.0, 1.0], [1.0, 1.0], [1.0, 0.85]],
        FaceDir::Down => [[0.0, 0.0], [0.0, 0.2], [1.0, 0.2], [1.0, 0.0]],
        _ => [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
    });
    (verts, indices)
}

/// Centered fallback arm mesh used for held throwables and guns without glTF hand bones.
pub fn bake_tactical_arm() -> (Vec<GpuVertex>, Vec<u32>) {
    bake_mc_player_arm(0)
}

/// Generate a crisp 16×16 RGBA texture for first-person arms.
/// When `tactical_gloves` is true: dark combat sleeve + tactical gloves.
/// When `tactical_gloves` is false: classic bare-hand + shirt-sleeve look.
pub fn arm_texture_rgba(tactical_gloves: bool) -> (u32, u32, Vec<u8>) {
    const W: u32 = 16;
    const H: u32 = 16;
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for x in 0..W {
            let subtle = (((x ^ y) & 1) as i16) * 5;
            let (r, g, b) = if tactical_gloves {
                if y < 10 {
                    (44 + subtle, 49 + subtle, 52 + subtle)
                } else if y == 10 {
                    (30 + subtle, 32 + subtle, 35 + subtle)
                } else if y < 12 {
                    (196 + subtle, 152 + subtle, 122 + subtle)
                } else {
                    (34 + subtle, 36 + subtle, 40 + subtle)
                }
            } else if y < 6 {
                // Classic shirt sleeve
                (48 + subtle, 126 + subtle, 148 + subtle)
            } else {
                // Bare forearm & hand (classic Steve tone)
                (198 + subtle, 152 + subtle, 120 + subtle)
            };
            rgba.extend_from_slice(&[r as u8, g as u8, b as u8, 255]);
        }
    }
    (W, H, rgba)
}

/// Bake a realistic 3D muzzle flash mesh:
/// 1) A front star burst perpendicular to the barrel (+Z facing camera) with jagged flame spikes
/// 2) 3 longitudinal crossed flame fins extending forward along -Z from the muzzle tip.
pub fn bake_muzzle_flash() -> (Vec<GpuVertex>, Vec<u32>) {
    let mut verts = Vec::with_capacity(64);
    let mut indices = Vec::with_capacity(96);

    let mut push_quad = |p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3| {
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for flip in [false, true] {
            let base = verts.len() as u32;
            let pts = if flip { [p0, p3, p2, p1] } else { [p0, p1, p2, p3] };
            let fuv = if flip {
                [uvs[0], uvs[3], uvs[2], uvs[1]]
            } else {
                uvs
            };
            for i in 0..4 {
                verts.push(GpuVertex {
                    pos: pts[i].to_array(),
                    normal: [0.0, 1.0, 0.0],
                    uv: fuv[i],
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    };

    // 1. Front star-burst crown right at the muzzle (shows jagged muzzle-brake / star spikes!).
    let sr = 0.16_f32;
    push_quad(
        Vec3::new(-sr, -sr, -0.02),
        Vec3::new(sr, -sr, -0.02),
        Vec3::new(sr, sr, -0.02),
        Vec3::new(-sr, sr, -0.02),
    );

    // 2. Three longitudinal flame cones extending forward (-Z) for 3D depth.
    for deg in [0.0_f32, 60.0, 120.0] {
        let (s, c) = deg.to_radians().sin_cos();
        let d = Vec3::new(c * 0.11, s * 0.11, 0.0);
        push_quad(
            -d,
            d,
            d * 0.35 + Vec3::new(0.0, 0.0, -0.32),
            -d * 0.35 + Vec3::new(0.0, 0.0, -0.32),
        );
    }

    (verts, indices)
}

/// Crisp jagged 6-point star muzzle flash RGBA texture (32×32) with white-hot core and sharp orange spikes.
pub fn muzzle_flash_rgba() -> (u32, u32, Vec<u8>) {
    const W: u32 = 32;
    const H: u32 = 32;
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        let ny = (y as f32 / (H - 1) as f32) * 2.0 - 1.0;
        for x in 0..W {
            let nx = (x as f32 / (W - 1) as f32) * 2.0 - 1.0;
            let dist = (nx * nx + ny * ny).sqrt();
            let angle = ny.atan2(nx);
            // 6 sharp jagged flame spikes + secondary sub-spikes
            let spikes = (angle * 3.0).cos().abs().powf(2.4) * 0.72
                + (angle * 6.0 + 0.5).cos().abs().powf(3.0) * 0.28;
            let max_r = 0.24 + spikes * 0.74;
            if dist > max_r {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let t = (1.0 - dist / max_r).clamp(0.0, 1.0);
                let core = (1.0 - dist / 0.34).clamp(0.0, 1.0);
                let r = 255u8;
                let g = (145.0 + t * 85.0 + core * 25.0).clamp(0.0, 255.0) as u8;
                let b = (25.0 + core * core * 230.0).clamp(0.0, 255.0) as u8;
                let a = ((t * 1.6).min(1.0) * 255.0) as u8;
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
    }
    (W, H, rgba)
}

/// Bake a tiny 1px-scale 3D muzzle smoke speck (`0.008` block cube).
pub fn bake_smoke_speck() -> (Vec<GpuVertex>, Vec<u32>) {
    let h = 0.006_f32;
    let min = Vec3::splat(-h);
    let max = Vec3::splat(h);
    let face_specs: [([Vec3; 4], Vec3); 6] = [
        ([Vec3::new(max.x, max.y, min.z), Vec3::new(max.x, min.y, min.z), Vec3::new(min.x, min.y, min.z), Vec3::new(min.x, max.y, min.z)], Vec3::NEG_Z),
        ([Vec3::new(min.x, max.y, max.z), Vec3::new(min.x, min.y, max.z), Vec3::new(max.x, min.y, max.z), Vec3::new(max.x, max.y, max.z)], Vec3::Z),
        ([Vec3::new(min.x, max.y, min.z), Vec3::new(min.x, min.y, min.z), Vec3::new(min.x, min.y, max.z), Vec3::new(min.x, max.y, max.z)], Vec3::NEG_X),
        ([Vec3::new(max.x, max.y, max.z), Vec3::new(max.x, min.y, max.z), Vec3::new(max.x, min.y, min.z), Vec3::new(max.x, max.y, min.z)], Vec3::X),
        ([Vec3::new(min.x, max.y, min.z), Vec3::new(min.x, max.y, max.z), Vec3::new(max.x, max.y, max.z), Vec3::new(max.x, max.y, min.z)], Vec3::Y),
        ([Vec3::new(min.x, min.y, max.z), Vec3::new(min.x, min.y, min.z), Vec3::new(max.x, min.y, min.z), Vec3::new(max.x, min.y, max.z)], Vec3::NEG_Y),
    ];
    let mut verts = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (corners, normal) in face_specs {
        let base = verts.len() as u32;
        for c in corners {
            verts.push(GpuVertex {
                pos: c.to_array(),
                normal: normal.to_array(),
                uv: [0.5, 0.5],
            });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, indices)
}

/// Soft gray RGBA texture for tiny 1px muzzle smoke wisps.
pub fn smoke_speck_rgba() -> (u32, u32, Vec<u8>) {
    (1, 1, vec![168, 172, 178, 175])
}

/// Bake a small double-sided 3D holographic red-dot reticle quad (`0.055 × 0.055` blocks)
/// mounted directly in gun-local space so it sways, bobs, and kicks naturally with the weapon!
pub fn bake_red_dot_reticle() -> (Vec<GpuVertex>, Vec<u32>) {
    let r = 0.032_f32;
    let p0 = Vec3::new(-r, -r, 0.0);
    let p1 = Vec3::new(r, -r, 0.0);
    let p2 = Vec3::new(r, r, 0.0);
    let p3 = Vec3::new(-r, r, 0.0);
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut verts = Vec::with_capacity(8);
    let mut indices = Vec::with_capacity(12);
    for flip in [false, true] {
        let base = verts.len() as u32;
        let pts = if flip { [p0, p3, p2, p1] } else { [p0, p1, p2, p3] };
        let fuv = if flip { [uvs[0], uvs[3], uvs[2], uvs[1]] } else { uvs };
        for i in 0..4 {
            verts.push(GpuVertex {
                pos: pts[i].to_array(),
                normal: [0.0, 0.0, 1.0],
                uv: fuv[i],
            });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, indices)
}

/// Crisp 32×32 glowing holographic red-dot + EOTech outer-tick ring RGBA texture.
pub fn red_dot_rgba() -> (u32, u32, Vec<u8>) {
    const W: u32 = 32;
    const H: u32 = 32;
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        let ny = (y as f32 / (H - 1) as f32) * 2.0 - 1.0;
        for x in 0..W {
            let nx = (x as f32 / (W - 1) as f32) * 2.0 - 1.0;
            let d = (nx * nx + ny * ny).sqrt();
            let in_dot = d <= 0.13;
            let in_ring = (d - 0.62).abs() <= 0.065;
            let on_cross = (nx.abs() < 0.075 && (0.48..=0.84).contains(&ny.abs()))
                || (ny.abs() < 0.075 && (0.48..=0.84).contains(&nx.abs()));
            if in_dot {
                rgba.extend_from_slice(&[255, 48, 38, 255]);
            } else if in_ring || on_cross {
                rgba.extend_from_slice(&[255, 58, 46, 175]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    (W, H, rgba)
}

/// Bake a tiny 3D ejected bullet casing box (`0.012 × 0.012 × 0.042` blocks).
pub fn bake_bullet_casing() -> (Vec<GpuVertex>, Vec<u32>) {
    let hw = 0.007_f32;
    let hl = 0.022_f32;
    let mut verts = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    push_box_faces(
        &mut verts,
        &mut indices,
        Vec3::new(-hw, -hw, -hl),
        Vec3::new(hw, hw, hl),
        |_| [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
    );
    (verts, indices)
}

/// Metallic brass rifle/pistol casing or red-hull shotgun shell RGBA texture (8×8).
pub fn casing_texture_rgba(shotgun_shell: bool) -> (u32, u32, Vec<u8>) {
    const W: u32 = 8;
    const H: u32 = 8;
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for _ in 0..W {
            let (r, g, b) = if shotgun_shell {
                if y < 2 {
                    (222u8, 182u8, 76u8) // brass rim
                } else {
                    (195u8, 36u8, 32u8) // red 12g hull
                }
            } else {
                (232u8, 192u8, 86u8) // bright metallic brass
            };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    (W, H, rgba)
}

/// Thin 3D tactical laser beam geometry projecting forward (`-Z`) from a weapon's laser diode.
pub fn bake_laser_beam() -> (Vec<GpuVertex>, Vec<u32>) {
    let r = 0.0042_f32;
    let len = 14.0_f32;
    let mut verts = Vec::with_capacity(16);
    let mut indices = Vec::with_capacity(24);
    let quads = [
        // Horizontal ribbon
        (
            [
                Vec3::new(-r, 0.0, 0.0),
                Vec3::new(r, 0.0, 0.0),
                Vec3::new(r, 0.0, -len),
                Vec3::new(-r, 0.0, -len),
            ],
            Vec3::Y,
        ),
        // Vertical ribbon
        (
            [
                Vec3::new(0.0, -r, 0.0),
                Vec3::new(0.0, r, 0.0),
                Vec3::new(0.0, r, -len),
                Vec3::new(0.0, -r, -len),
            ],
            Vec3::X,
        ),
    ];
    for (pts, n) in quads {
        let base = verts.len() as u32;
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for i in 0..4 {
            verts.push(GpuVertex {
                pos: pts[i].to_array(),
                normal: n.to_array(),
                uv: uvs[i],
            });
        }
        indices.extend_from_slice(&[
            base, base + 1, base + 2, base, base + 2, base + 3,
            base, base + 2, base + 1, base, base + 3, base + 2,
        ]);
    }
    (verts, indices)
}

/// Glowing translucent RGBA texture for a tactical laser beam (`0xRRGGBB`).
pub fn laser_beam_rgba(rgb: u32) -> (u32, u32, Vec<u8>) {
    let r = ((rgb >> 16) & 0xFF) as u8;
    let g = ((rgb >> 8) & 0xFF) as u8;
    let b = (rgb & 0xFF) as u8;
    let mut rgba = Vec::with_capacity(4 * 4 * 4);
    for y in 0..4u32 {
        let fade = 225u8.saturating_sub((y * 44) as u8);
        for _ in 0..4u32 {
            rgba.extend_from_slice(&[r, g, b, fade]);
        }
    }
    (4, 4, rgba)
}

/// Bake a multi-part 3D Molotov Cocktail glass bottle with amber fuel, tapered neck,
/// stuffed cloth rag wick, and lit orange-yellow flame tip (centered around origin, ~0.34m tall).
pub fn bake_molotov_bottle() -> (Vec<GpuVertex>, Vec<u32>) {
    let mut verts = Vec::with_capacity(192);
    let mut indices = Vec::with_capacity(288);

    // Helper: append an axis-aligned box mapped to one of 4 horizontal texture quadrants (u in [q*0.25, (q+1)*0.25]).
    let mut push_box = |min: Vec3, max: Vec3, quad: u32| {
        let u0 = (quad as f32) * 0.25 + 0.02;
        let u1 = (quad as f32 + 1.0) * 0.25 - 0.02;
        let uvs = [[u0, 0.02], [u0, 0.98], [u1, 0.98], [u1, 0.02]];
        push_box_faces(&mut verts, &mut indices, min, max, |_| uvs);
    };

    // Quadrant 0: amber gasoline lower body
    push_box(Vec3::new(-0.056, -0.145, -0.056), Vec3::new(0.056, -0.010, 0.056), 0);
    // Quadrant 1: dark olive-green bottle upper body, tapered shoulder, neck & lip
    push_box(Vec3::new(-0.056, -0.010, -0.056), Vec3::new(0.056, 0.032, 0.056), 1);
    push_box(Vec3::new(-0.042, 0.032, -0.042), Vec3::new(0.042, 0.068, 0.042), 1);
    push_box(Vec3::new(-0.024, 0.068, -0.024), Vec3::new(0.024, 0.142, 0.024), 1);
    push_box(Vec3::new(-0.030, 0.130, -0.030), Vec3::new(0.030, 0.148, 0.030), 1);
    // Quadrant 2: stuffed cloth rag wick coming out of neck & draping over side
    push_box(Vec3::new(-0.018, 0.145, -0.018), Vec3::new(0.022, 0.198, 0.018), 2);
    push_box(Vec3::new(0.012, 0.132, -0.016), Vec3::new(0.058, 0.192, 0.016), 2);
    // Quadrant 3: lit glowing orange-yellow flame burning on the rag!
    push_box(Vec3::new(0.036, 0.180, -0.026), Vec3::new(0.082, 0.242, 0.026), 3);
    push_box(Vec3::new(0.046, 0.228, -0.016), Vec3::new(0.072, 0.270, 0.016), 3);

    (verts, indices)
}

/// 32×8 4-material atlas for `bake_molotov_bottle()` (amber fuel | olive glass | cloth rag | bright flame).
pub fn molotov_texture_rgba() -> (u32, u32, Vec<u8>) {
    const W: u32 = 32;
    const H: u32 = 8;
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for x in 0..W {
            let quad = x / 8;
            let px = match quad {
                // Q0: rich amber gasoline inside bottle with subtle highlight band
                0 => {
                    if x == 2 {
                        [245, 178, 66, 255]
                    } else if y < 2 {
                        [188, 92, 22, 255]
                    } else {
                        [216, 122, 28, 255]
                    }
                }
                // Q1: dark green-brown bottle glass with specular streak
                1 => {
                    if x == 10 {
                        [112, 148, 92, 255]
                    } else {
                        [52, 82, 46, 255]
                    }
                }
                // Q2: dirty off-white cloth rag wick (charred near top)
                2 => {
                    if y < 2 {
                        [120, 96, 78, 255]
                    } else {
                        [224, 212, 188, 255]
                    }
                }
                // Q3: vibrant burning orange-yellow flame tip
                _ => {
                    if y > 4 {
                        [255, 242, 130, 255]
                    } else {
                        [255, 124, 22, 255]
                    }
                }
            };
            rgba.extend_from_slice(&px);
        }
    }
    (W, H, rgba)
}


/// Unit billboard quad (`[-0.5, +0.5]` in XY) for custom large 3D volumetric CS:GO smoke clouds.
pub fn bake_billboard_quad() -> (Vec<GpuVertex>, Vec<u32>) {
    let verts = vec![
        GpuVertex { pos: [-0.5, -0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.0, 1.0] },
        GpuVertex { pos: [ 0.5, -0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [1.0, 1.0] },
        GpuVertex { pos: [ 0.5,  0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [1.0, 0.0] },
        GpuVertex { pos: [-0.5,  0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.0, 0.0] },
    ];
    let indices = vec![0, 1, 2, 0, 2, 3];
    (verts, indices)
}

/// 64×64 soft multi-lobe volumetric CS:GO smoke puff RGBA texture (dense opaque center, soft cloud edges).
pub fn smoke_puff_rgba() -> (u32, u32, Vec<u8>) {
    const W: u32 = 64;
    const H: u32 = 64;
    const LOBES: [(f32, f32, f32); 6] = [
        (0.0, 0.0, 0.62),
        (-0.28, -0.14, 0.44),
        (0.28, -0.10, 0.46),
        (-0.18, 0.24, 0.44),
        (0.22, 0.22, 0.42),
        (0.0, -0.28, 0.40),
    ];
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        let ny = (y as f32 / (H - 1) as f32) * 2.0 - 1.0;
        for x in 0..W {
            let nx = (x as f32 / (W - 1) as f32) * 2.0 - 1.0;
            let mut density = 0.0_f32;
            for &(lx, ly, lr) in &LOBES {
                let d = ((nx - lx).powi(2) + (ny - ly).powi(2)).sqrt();
                let t = (1.0 - d / lr).clamp(0.0, 1.0);
                density = density.max(t * t * (3.0 - 2.0 * t));
            }
            let edge_d = (nx * nx + ny * ny).sqrt();
            let edge_fade = (1.0 - ((edge_d - 0.78) / 0.22).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let alpha = (density * edge_fade * 1.45).clamp(0.0, 1.0);
            let shade = (204.0 - ny * 26.0 + density * 16.0).clamp(138.0, 234.0);
            let r = (shade * 0.96) as u8;
            let g = (shade * 0.98) as u8;
            let b = shade as u8;
            let a = (alpha * 255.0) as u8;
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    (W, H, rgba)
}

/// Bake the 3D flying RPG-7 rocket projectile mesh and RGBA texture (nose pointing `-Z`, booster tail `+Z`).
/// Prefers TaC's real 44-element `assets/tac/models/special/rpg7_rocket.json` + texture if installed,
/// otherwise builds a crisp procedural PG-7V olive-green warhead with booster tube and fins.
pub fn bake_rpg_rocket_mesh_and_tex(
    reg: &crate::pack::GunpackRegistry,
) -> (Vec<GpuVertex>, Vec<u32>, u32, u32, Vec<u8>) {
    for pack_idx in 0..reg.packs.len() {
        let pidx = pack_idx as u16;
        if let Some(geo) = reg.load_standalone_model(pidx, "assets/tac/models/special/rpg7_rocket.json") {
            let (mut verts, indices, submeshes) = bake_geometry_multi(&geo, None, 1.0 / 16.0);
            if !verts.is_empty() && !indices.is_empty() {
                // Center the TaC rocket mesh around origin (bounds X:[6.58..9.43], Y:[4.03..6.88], Z:[-13.55..19.04]).
                let offset = [8.0 / 16.0, 5.45 / 16.0, 2.75 / 16.0];
                for v in &mut verts {
                    v.pos[0] -= offset[0];
                    v.pos[1] -= offset[1];
                    v.pos[2] -= offset[2];
                }
                let tex_opt = submeshes
                    .iter()
                    .find_map(|s| s.texture_key.as_deref())
                    .and_then(|tref| reg.resolve_texture_entry(pidx, tref))
                    .and_then(|ep| reg.read_pack_entry(pidx, &ep).ok())
                    .and_then(|png| decode_png_rgba(&png).ok());
                if let Some((w, h, rgba)) = tex_opt {
                    return (verts, indices, w, h, rgba);
                }
                return (verts, indices, 1, 1, vec![78, 92, 62, 255]);
            }
        }
    }

    // Procedural fallback PG-7V warhead (nose `-Z`, booster tail `+Z`)
    let mut verts = Vec::with_capacity(144);
    let mut indices = Vec::with_capacity(216);
    let uvs = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    // Warhead bulb + nose fuse + booster motor tube + 4 tail stabilizer fins
    push_box_faces(&mut verts, &mut indices, Vec3::new(-0.075, -0.075, -0.52), Vec3::new(0.075, 0.075, -0.10), |_| uvs);
    push_box_faces(&mut verts, &mut indices, Vec3::new(-0.032, -0.032, -0.68), Vec3::new(0.032, 0.032, -0.52), |_| uvs);
    push_box_faces(&mut verts, &mut indices, Vec3::new(-0.038, -0.038, -0.10), Vec3::new(0.038, 0.038, 0.62), |_| uvs);
    push_box_faces(&mut verts, &mut indices, Vec3::new(-0.14, -0.010, 0.42), Vec3::new(0.14, 0.010, 0.60), |_| uvs);
    push_box_faces(&mut verts, &mut indices, Vec3::new(-0.010, -0.14, 0.42), Vec3::new(0.010, 0.14, 0.60), |_| uvs);
    (verts, indices, 1, 1, vec![74, 92, 58, 255])
}
