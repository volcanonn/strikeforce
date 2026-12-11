//! Unified, cache-friendly 3D skeletal model and keyframe animation representation.
//!
//! Both Bedrock `.geo.json` + `.animation.json` (TaCZ) and Minecraft special JSON +
//! `.gltf` (TaC Classic) compile down into these exact same flat structures:
//! - Bones are stored in topological order (`parent < child`), so per-frame pose
//!   evaluation is a single forward loop over a contiguous slice with zero recursion.
//! - Animation channels are pre-sorted contiguous `Box<[Keyframe]>` arrays.

pub use glam::{EulerRot, Mat4, Quat, Vec3};

/// Dense index into `ModelGeometry::bones`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BoneId(pub u16);

/// Face indices matching Minecraft/Bedrock cuboid convention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FaceDir {
    North = 0,
    East = 1,
    South = 2,
    West = 3,
    Up = 4,
    Down = 5,
}

/// UV rectangle for one cuboid face, normalized to `[0.0, 1.0]` texture space.
#[derive(Clone, Copy, Debug, Default)]
pub struct FaceUv {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    /// Texture index into `ModelGeometry::textures`, or `u16::MAX` if face is culled/absent.
    pub texture_index: u16,
    /// Quarter-turn UV rotation in degrees (0, 90, 180, 270).
    pub rotation_deg: u16,
}

impl FaceUv {
    pub const NONE: Self = Self {
        u0: 0.0,
        v0: 0.0,
        u1: 0.0,
        v1: 0.0,
        texture_index: u16::MAX,
        rotation_deg: 0,
    };

    #[inline]
    pub const fn is_visible(self) -> bool {
        self.texture_index != u16::MAX
    }
}

/// One oriented cuboid (box) belonging to a bone.
#[derive(Clone, Copy, Debug)]
pub struct Cuboid {
    /// Minimum corner in model units (1/16 block).
    pub from: Vec3,
    /// Maximum corner in model units (1/16 block).
    pub to: Vec3,
    /// Local rotation pivot in model units.
    pub pivot: Vec3,
    /// Local Euler rotation in degrees (XYZ).
    pub rotation_deg: Vec3,
    /// Uniform inflate/dilation in model units (Bedrock `inflate`).
    pub inflate: f32,
    /// Per-face UV rectangles ordered by `FaceDir` (N, E, S, W, U, D).
    pub faces: [FaceUv; 6],
}

/// One bone in a topologically sorted skeletal hierarchy (`parent < self`).
#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    /// Parent bone index; always strictly less than this bone's index if `Some`.
    pub parent: Option<u16>,
    /// Pivot point in model space (1/16 block units).
    pub pivot: Vec3,
    /// Bind-pose Euler rotation in degrees.
    pub bind_rotation_deg: Vec3,
    /// Bind-pose translation offset.
    pub bind_translation: Vec3,
    /// Range `[cube_start .. cube_start + cube_count)` into `ModelGeometry::cuboids`.
    pub cube_start: u32,
    pub cube_count: u32,
}

/// Flat, GPU-upload-friendly skeletal model geometry.
#[derive(Clone, Debug)]
pub struct ModelGeometry {
    pub name: String,
    pub texture_size: [u16; 2],
    /// Texture asset paths referenced by `FaceUv::texture_index`.
    pub textures: Box<[String]>,
    /// Topologically sorted bones (`parent < child`).
    pub bones: Box<[Bone]>,
    /// Contiguous array of all cuboids across all bones.
    pub cuboids: Box<[Cuboid]>,
}

impl ModelGeometry {
    /// Find a bone by name (used once at bind/setup time, not in hot loops).
    pub fn find_bone(&self, name: &str) -> Option<BoneId> {
        self.bones
            .iter()
            .position(|b| b.name == name)
            .map(|idx| BoneId(idx as u16))
    }

    /// Evaluates world/model-space `Mat4` for every bone into caller-provided `out` slice
    /// (zero heap allocations per frame).
    ///
    /// `local_overrides` may optionally supply animated `(translation, rotation, scale)`
    /// per bone index.
    pub fn evaluate_pose(&self, local_overrides: &[Option<BoneTransform>], out: &mut [Mat4]) {
        debug_assert_eq!(out.len(), self.bones.len());
        for (i, bone) in self.bones.iter().enumerate() {
            let anim = local_overrides.get(i).and_then(|o| *o);
            let local = bone_local_matrix(bone, anim);
            out[i] = match bone.parent {
                Some(p) => out[p as usize] * local,
                None => local,
            };
        }
    }
}

/// Animated local transform for a single bone.
#[derive(Clone, Copy, Debug)]
pub struct BoneTransform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

#[inline]
fn bone_local_matrix(bone: &Bone, anim: Option<BoneTransform>) -> Mat4 {
    let bind_rot = Quat::from_euler(
        EulerRot::ZYX,
        bone.bind_rotation_deg.z.to_radians(),
        bone.bind_rotation_deg.y.to_radians(),
        bone.bind_rotation_deg.x.to_radians(),
    );
    let (t, r, s) = match anim {
        Some(a) => (
            bone.bind_translation + a.translation,
            bind_rot * a.rotation,
            a.scale,
        ),
        None => (bone.bind_translation, bind_rot, Vec3::ONE),
    };
    let to_pivot = Mat4::from_translation(bone.pivot);
    let from_pivot = Mat4::from_translation(-bone.pivot);
    let xform = Mat4::from_scale_rotation_translation(s, r, t);
    to_pivot * xform * from_pivot
}

/// Keyframe interpolation mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Interp {
    Linear = 0,
    Step = 1,
    CatmullRom = 2,
}

/// Single vec3 keyframe (translation, Euler rotation in degrees, or scale).
#[derive(Clone, Copy, Debug)]
pub struct Vec3Keyframe {
    pub time: f32,
    pub value: Vec3,
    pub interp: Interp,
}

/// Single quaternion keyframe (used by glTF rotation tracks).
#[derive(Clone, Copy, Debug)]
pub struct QuatKeyframe {
    pub time: f32,
    pub value: Quat,
    pub interp: Interp,
}

/// Rotation channel representation (either Bedrock Euler degrees or glTF Quat).
#[derive(Clone, Debug)]
pub enum RotationTrack {
    Empty,
    EulerDeg(Box<[Vec3Keyframe]>),
    Quat(Box<[QuatKeyframe]>),
}

/// Keyframed animation curves for one named bone.
#[derive(Clone, Debug)]
pub struct BoneTrack {
    pub bone_name: String,
    pub translation: Box<[Vec3Keyframe]>,
    pub rotation: RotationTrack,
    pub scale: Box<[Vec3Keyframe]>,
}

impl BoneTrack {
    /// Sample this track at `time` seconds with zero heap allocations.
    #[inline]
    pub fn sample(&self, time: f32) -> BoneTransform {
        let translation = sample_vec3(&self.translation, time, Vec3::ZERO);
        let scale = sample_vec3(&self.scale, time, Vec3::ONE);
        let rotation = match &self.rotation {
            RotationTrack::Empty => Quat::IDENTITY,
            RotationTrack::EulerDeg(keys) => {
                let deg = sample_vec3(keys, time, Vec3::ZERO);
                Quat::from_euler(
                    EulerRot::ZYX,
                    deg.z.to_radians(),
                    deg.y.to_radians(),
                    deg.x.to_radians(),
                )
            }
            RotationTrack::Quat(keys) => sample_quat(keys, time),
        };
        BoneTransform {
            translation,
            rotation,
            scale,
        }
    }
}

/// Timed sound cue embedded inside an animation clip.
#[derive(Clone, Debug)]
pub struct SoundCue {
    pub time: f32,
    pub effect: String,
}

/// Node in an animation-owned hierarchy (used by TaC Classic glTF files whose
/// parent-child skeleton lives in the `.gltf` rather than the item JSON).
#[derive(Clone, Debug)]
pub struct AnimNode {
    pub name: String,
    pub parent: Option<u16>,
    pub rest_translation: Vec3,
    pub rest_rotation: Quat,
    pub rest_scale: Vec3,
    pub track_idx: Option<u16>,
}

/// Pre-resolved O(1) glTF node indices for every logical weapon/hand part role,
/// computed once at animation load time so per-frame evaluation does zero node scanning or string allocation!
#[derive(Clone, Copy, Debug, Default)]
pub struct GltfRoleMap {
    pub body: Option<u16>,
    pub right_hand: Option<u16>,
    pub left_hand: Option<u16>,
    pub mag: Option<u16>,
    pub bolt: Option<u16>,
    pub pump: Option<u16>,
    pub barrel: Option<u16>,
    pub hammer: Option<u16>,
    pub cap: Option<u16>,
    pub bullet_chain: Option<u16>,
    pub bullet: Option<u16>,
    pub rotate: Option<u16>,
}

/// Complete animation clip (e.g. `reload_tactical`, `reload_empty`, `draw`, `inspect`).
#[derive(Clone, Debug)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f32,
    pub looping: bool,
    pub tracks: Box<[BoneTrack]>,
    /// Optional topologically sorted node hierarchy (populated for glTF animations).
    pub nodes: Box<[AnimNode]>,
    /// Pre-resolved O(1) glTF node indices for all logical part roles.
    pub role_nodes: GltfRoleMap,
    pub sound_cues: Box<[SoundCue]>,
}

impl AnimationClip {
    /// Evaluate a delta transform matrix (`anim_world * rest_world^-1`) for a named
    /// part role (`"body"`, `"mag"`, `"bolt"`) in a glTF hierarchy at `time` seconds.
    pub fn sample_gltf_part_delta(&self, part_role: &str, time: f32) -> Option<Mat4> {
        let (rest_world, anim_world) = self.eval_gltf_chain(part_role, time)?;
        let mut delta = anim_world * rest_world.inverse();
        // Sanity clamp translation magnitude so malformed glTF exports can never fling parts off-screen.
        let t = delta.w_axis.truncate();
        let len = t.length();
        if !len.is_finite() {
            return Some(Mat4::IDENTITY);
        }
        if len > 1.8 {
            let clamped = t * (1.8 / len);
            delta.w_axis = glam::Vec4::new(clamped.x, clamped.y, clamped.z, 1.0);
        }
        Some(delta)
    }

    /// Evaluate the animated world-space matrix (`anim_world`) for a named glTF node
    /// (such as `"right_hand"` or `"left_hand"`) directly in `[0..1]` Blockbench model space.
    pub fn sample_gltf_node_world(&self, part_role: &str, time: f32) -> Option<Mat4> {
        let (_, anim_world) = self.eval_gltf_chain(part_role, time)?;
        Some(anim_world)
    }

    fn node_depth(&self, mut idx: usize) -> usize {
        let mut d = 0;
        while let Some(p) = self.nodes.get(idx).and_then(|n| n.parent) {
            d += 1;
            idx = p as usize;
            if d >= 16 {
                break;
            }
        }
        d
    }

    fn has_ancestor_matching(&self, mut idx: usize, pred: impl Fn(&str) -> bool) -> bool {
        let mut steps = 0;
        while let Some(p) = self.nodes.get(idx).and_then(|n| n.parent) {
            let p_idx = p as usize;
            if let Some(pn) = self.nodes.get(p_idx)
                && pred(&pn.name)
            {
                return true;
            }
            idx = p_idx;
            steps += 1;
            if steps >= 16 {
                break;
            }
        }
        false
    }

    fn chain_is_animated(&self, mut idx: usize) -> bool {
        let mut steps = 0;
        while let Some(node) = self.nodes.get(idx) {
            if node.track_idx.is_some() {
                return true;
            }
            let Some(p) = node.parent else { break };
            idx = p as usize;
            steps += 1;
            if steps >= 16 {
                break;
            }
        }
        false
    }

    fn find_best_node(&self, part_role: &str) -> Option<usize> {
        let is_subpart = |name: &str| {
            let n = name.to_ascii_lowercase();
            (n.contains("mag") && !n.contains("magnum"))
                || n.contains("megazing")
                || n.contains("clip")
                || n.contains("drum")
                || n.contains("bolt")
                || n.contains("slide")
                || n.contains("pump")
                || n.contains("charge")
                || n.contains("hand")
                || (n.contains("arm") && !n.contains("firearm"))
        };

        let mut best: Option<(usize, bool, usize)> = None; // (node_idx, animated, depth)
        for (idx, node) in self.nodes.iter().enumerate() {
            if !matches_part_role(&node.name, part_role) {
                continue;
            }
            // Never pick a child of a magazine/bolt/hand node as the main gun `"body"`!
            if part_role == "body" && self.has_ancestor_matching(idx, is_subpart) {
                continue;
            }
            let animated = self.chain_is_animated(idx);
            let depth = self.node_depth(idx);
            // Prefer animated nodes over static wrappers, then shallowest depth!
            let is_better = match best {
                None => true,
                Some((_, best_anim, best_depth)) => {
                    (animated && !best_anim) || (animated == best_anim && depth < best_depth)
                }
            };
            if is_better {
                best = Some((idx, animated, depth));
            }
        }
        best.map(|(idx, _, _)| idx)
    }

    /// Precompute O(1) node role indices once when loading a glTF animation clip!
    pub fn build_role_map(nodes: &[AnimNode]) -> GltfRoleMap {
        if nodes.is_empty() {
            return GltfRoleMap::default();
        }
        let dummy = AnimationClip {
            name: String::new(),
            duration: 0.0,
            looping: false,
            tracks: Box::new([]),
            nodes: nodes.to_vec().into_boxed_slice(),
            role_nodes: GltfRoleMap::default(),
            sound_cues: Box::new([]),
        };
        GltfRoleMap {
            body: dummy.find_best_node("body").map(|i| i as u16),
            right_hand: dummy.find_best_node("right_hand").map(|i| i as u16),
            left_hand: dummy.find_best_node("left_hand").map(|i| i as u16),
            mag: dummy.find_best_node("mag").map(|i| i as u16),
            bolt: dummy.find_best_node("bolt").map(|i| i as u16),
            pump: dummy.find_best_node("pump").map(|i| i as u16),
            barrel: dummy.find_best_node("barrel").map(|i| i as u16),
            hammer: dummy.find_best_node("hammer").map(|i| i as u16),
            cap: dummy.find_best_node("cap").map(|i| i as u16),
            bullet_chain: dummy.find_best_node("bullet_chain").map(|i| i as u16),
            bullet: dummy.find_best_node("bullet").map(|i| i as u16),
            rotate: dummy.find_best_node("rotate").map(|i| i as u16),
        }
    }

    #[inline]
    fn resolve_cached_role(&self, part_role: &str) -> Option<usize> {
        let cached = match part_role {
            "body" => self.role_nodes.body,
            "right_hand" => self.role_nodes.right_hand,
            "left_hand" => self.role_nodes.left_hand,
            "mag" | "mag_standard" | "mag_extended" | "mag_drum" => self.role_nodes.mag,
            "bolt" | "bolt_handle" | "bolt_tail" | "slide" | "slide_light" | "pull" => {
                self.role_nodes.bolt
            }
            "pump" => self.role_nodes.pump,
            "barrel" | "barrel_standard" => self.role_nodes.barrel,
            "hammer" => self.role_nodes.hammer,
            "cap" => self.role_nodes.cap,
            "bullet_chain" | "bullet_chain_cover" => self.role_nodes.bullet_chain,
            "bullet" | "rocket" => self.role_nodes.bullet,
            "rotate" => self.role_nodes.rotate,
            _ => return self.find_best_node(part_role),
        };
        cached.map(|i| i as usize)
    }

    fn eval_gltf_chain(&self, part_role: &str, time: f32) -> Option<(Mat4, Mat4)> {
        if self.nodes.is_empty() {
            return None;
        }
        let target_idx = self.resolve_cached_role(part_role)?;

        let mut chain = [0usize; 16];
        let mut depth = 0usize;
        let mut cur = Some(target_idx);
        while let Some(idx) = cur {
            if depth >= chain.len() {
                break;
            }
            chain[depth] = idx;
            depth += 1;
            cur = self.nodes[idx].parent.map(|p| p as usize);
        }

        let mut rest_world = Mat4::IDENTITY;
        let mut anim_world = Mat4::IDENTITY;
        for i in (0..depth).rev() {
            let node = &self.nodes[chain[i]];
            let rest_local = Mat4::from_scale_rotation_translation(
                node.rest_scale,
                node.rest_rotation,
                node.rest_translation,
            );
            rest_world = rest_world * rest_local;

            let anim_local = if let Some(t_idx) = node.track_idx {
                let tr = &self.tracks[t_idx as usize];
                let t = if tr.translation.is_empty() {
                    node.rest_translation
                } else {
                    sample_vec3(&tr.translation, time, node.rest_translation)
                };
                let r = match &tr.rotation {
                    RotationTrack::Empty => node.rest_rotation,
                    RotationTrack::Quat(q) => sample_quat(q, time),
                    RotationTrack::EulerDeg(e) => {
                        let d = sample_vec3(e, time, Vec3::ZERO);
                        Quat::from_euler(
                            EulerRot::ZYX,
                            d.z.to_radians(),
                            d.y.to_radians(),
                            d.x.to_radians(),
                        )
                    }
                };
                let s = if tr.scale.is_empty() {
                    node.rest_scale
                } else {
                    sample_vec3(&tr.scale, time, node.rest_scale)
                };
                Mat4::from_scale_rotation_translation(s, r, t)
            } else {
                rest_local
            };
            anim_world = anim_world * anim_local;
        }

        Some((rest_world, anim_world))
    }
}

fn matches_part_role(node_name: &str, role: &str) -> bool {
    let n = node_name.to_ascii_lowercase();
    match role {
        "right_hand" => n == "righthand" || n == "right_hand" || n == "right_arm" || n == "rightarm",
        "left_hand" => n == "lefthand" || n == "left_hand" || n == "left_arm" || n == "leftarm",
        "mag" | "mag_standard" | "mag_extended" | "mag_drum" => {
            (n.contains("mag") && !n.contains("magnum"))
                || n.contains("megazing")
                || n.contains("clip")
                || n.contains("drum")
                || n.contains("cylinder")
        }
        "bolt" | "bolt_handle" | "bolt_tail" | "slide" | "slide_light" | "pull" => {
            n.contains("bolt")
                || n.contains("slide")
                || n.contains("charge")
                || n.contains("pull")
                || (n.contains("handle") && !n.contains("carry"))
        }
        "pump" => n.contains("pump") || n.contains("forend") || n.contains("handguard"),
        "barrel" | "barrel_standard" => n.contains("barrel") || n.contains("front"),
        "hammer" => n.contains("hammer"),
        "cap" => n.contains("cap") || n.contains("cover"),
        "bullet_chain" | "bullet_chain_cover" => n.contains("chain") || n.contains("belt"),
        "bullet" | "rocket" => n.contains("bullet") || n.contains("shell") || n.contains("rocket") || n.contains("warhead"),
        "rotate" => n.contains("rotate") || n.contains("cylinder") || n.contains("swing"),
        "body" => {
            !n.is_empty()
                && !n.chars().all(|c| c.is_ascii_digit())
                && n != "fix"
                && !n.contains("hand")
                && !(n.contains("arm") && !n.contains("firearm"))
                && !(n.contains("mag") && !n.contains("magnum"))
                && !n.contains("megazing")
                && !n.contains("clip")
                && !n.contains("drum")
                && !n.contains("bolt")
                && !n.contains("slide")
                && !n.contains("pump")
                && !n.contains("charge")
                && !n.contains("cap")
                && !n.contains("chain")
                && !n.contains("hammer")
                && !n.starts_with("bone")
                && n != "r"
                && n != "l"
                && n != "right"
                && n != "left"
                && n != "camera"
        }
        _ => n == role,
    }
}

/// Binary-search + interpolate a sorted `Vec3Keyframe` slice.
#[inline]
pub fn sample_vec3(keys: &[Vec3Keyframe], time: f32, default: Vec3) -> Vec3 {
    if keys.is_empty() {
        return default;
    }
    if keys.len() == 1 || time <= keys[0].time {
        return keys[0].value;
    }
    let last = keys.len() - 1;
    if time >= keys[last].time {
        return keys[last].value;
    }
    let idx = keys.partition_point(|k| k.time <= time);
    let i0 = idx.saturating_sub(1);
    let i1 = idx.min(last);
    let k0 = keys[i0];
    let k1 = keys[i1];
    let dt = k1.time - k0.time;
    if dt <= 1e-6 || k0.interp == Interp::Step {
        return k0.value;
    }
    let t = ((time - k0.time) / dt).clamp(0.0, 1.0);
    match k0.interp {
        Interp::Step => k0.value,
        Interp::Linear => k0.value.lerp(k1.value, t),
        Interp::CatmullRom => {
            let p0 = keys[i0.saturating_sub(1)].value;
            let p1 = k0.value;
            let p2 = k1.value;
            let p3 = keys[(i1 + 1).min(last)].value;
            catmull_rom(p0, p1, p2, p3, t)
        }
    }
}

#[inline]
fn catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

#[inline]
pub fn sample_quat(keys: &[QuatKeyframe], time: f32) -> Quat {
    if keys.is_empty() {
        return Quat::IDENTITY;
    }
    if keys.len() == 1 || time <= keys[0].time {
        return keys[0].value;
    }
    let last = keys.len() - 1;
    if time >= keys[last].time {
        return keys[last].value;
    }
    let idx = keys.partition_point(|k| k.time <= time);
    let i0 = idx.saturating_sub(1);
    let i1 = idx.min(last);
    let k0 = keys[i0];
    let k1 = keys[i1];
    let dt = k1.time - k0.time;
    if dt <= 1e-6 || k0.interp == Interp::Step {
        return k0.value;
    }
    let t = ((time - k0.time) / dt).clamp(0.0, 1.0);
    k0.value.slerp(k1.value, t)
}
