//! Zero-allocation skeletal animation player & procedural viewmodel motion.
//!
//! Uses keyframed animations directly from loaded TaCZ (`.animation.json`) and
//! TaC Classic (`.gltf`) gunpacks, layered with damped procedural springs for:
//! - Smooth hip-to-ADS alignment
//! - Recoil kick & recovery (both viewmodel and camera shake)
//! - Subtle idle breathing & sway (damped while ADS)
//! - Visible half-open bolt/slide offset when a weapon is jammed

use glam::{Mat4, Vec3};

use crate::pack::model::{AnimationClip, BoneTransform, ModelGeometry};
use crate::pack::weapon::{AttachmentStats, GunDef};

/// Logical animation slots mapped to TaCZ / TaC gunpack clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimSlot {
    Idle,
    Draw,
    Shoot,
    ReloadTactical,
    ReloadEmpty,
    ReloadIntro,
    ReloadLoop,
    ReloadEnd,
    Inspect,
    Bolt,
    ClearJam,
}

impl AnimSlot {
    /// Preferred animation clip names to search for in a gunpack.
    pub const fn candidate_names(self) -> &'static [&'static str] {
        match self {
            AnimSlot::Idle => &["static_idle", "idle", "static"],
            AnimSlot::Draw => &["draw"],
            AnimSlot::Shoot => &["shoot", "fire"],
            AnimSlot::ReloadTactical => &["reload_tactical", "reload_normal", "reload"],
            AnimSlot::ReloadEmpty => &["reload_empty", "reload"],
            AnimSlot::ReloadIntro => &["reload_intro"],
            AnimSlot::ReloadLoop => &["reload_loop"],
            AnimSlot::ReloadEnd => &["reload_end"],
            AnimSlot::Inspect => &["inspect", "inspect_empty"],
            AnimSlot::Bolt => &["bolt"],
            AnimSlot::ClearJam => &["clear_jam"],
        }
    }
}

/// Plays a bound `AnimationClip` with pre-resolved `bone_idx -> track_idx` bindings
/// so per-frame evaluation performs zero string hashing or heap allocations.
#[derive(Clone, Debug, Default)]
pub struct AnimationPlayer {
    active_slot: Option<AnimSlot>,
    active_clip: Option<AnimationClip>,
    /// Rest/idle clip (`*_static.gltf` or `static_idle`) used whenever no one-shot animation is playing,
    /// so both first-person arms stay positioned cleanly on the gun's grip and handguard.
    idle_clip: Option<AnimationClip>,
    /// Pre-resolved `(model_bone_index, clip_track_index)` pairs.
    bindings: Vec<(u16, usize)>,
    time_secs: f32,
    playback_speed: f32,
    /// Reusable per-bone transform scratch buffer (sized to `model.bones.len()`).
    pub bone_transforms: Vec<Option<BoneTransform>>,
}

impl AnimationPlayer {
    pub fn set_idle_clip(&mut self, clip: Option<AnimationClip>) {
        self.idle_clip = clip;
    }

    /// Bind and start playing `clip` against `model` at `speed` (1.0 = normal, 2.0 = 2x faster).
    /// Returns the effective wall-clock duration in seconds (`clip.duration / speed`).
    pub fn play_with_speed(
        &mut self,
        slot: AnimSlot,
        clip: AnimationClip,
        model: &ModelGeometry,
        speed: f32,
    ) -> f32 {
        self.bindings.clear();
        for (t_idx, track) in clip.tracks.iter().enumerate() {
            if let Some(bone_id) = model.find_bone(&track.bone_name) {
                self.bindings.push((bone_id.0, t_idx));
            }
        }
        self.bone_transforms.resize(model.bones.len(), None);
        let eff_speed = speed.clamp(0.25, 4.0);
        let eff_dur = if clip.duration > 1e-4 {
            clip.duration / eff_speed
        } else {
            0.0
        };
        self.active_slot = Some(slot);
        self.active_clip = Some(clip);
        self.time_secs = 0.0;
        self.playback_speed = eff_speed;
        eff_dur
    }

    pub fn clear(&mut self) {
        self.active_slot = None;
        self.active_clip = None;
        self.idle_clip = None;
        self.bindings.clear();
        self.time_secs = 0.0;
        self.playback_speed = 1.0;
        for slot in &mut self.bone_transforms {
            *slot = None;
        }
    }

    /// Stop the current one-shot animation immediately while preserving the gun's `idle_clip` pose.
    pub fn stop_active(&mut self) {
        self.active_slot = None;
        self.active_clip = None;
        self.bindings.clear();
        self.time_secs = 0.0;
        self.playback_speed = 1.0;
        for slot in &mut self.bone_transforms {
            *slot = None;
        }
    }

    #[inline]
    pub fn active_slot(&self) -> Option<AnimSlot> {
        self.active_slot
    }

    /// Evaluate the glTF hierarchy delta matrix for a TaC Classic part (`"body"`, `"mag_standard"`, `"bolt"`, `"slide"`).
    /// Returns `Mat4::IDENTITY` when no glTF animation is active or no matching node exists.
    #[inline]
    pub fn gltf_part_delta(&self, part_role: &str) -> Mat4 {
        let Some(clip) = &self.active_clip else {
            return Mat4::IDENTITY;
        };
        clip.sample_gltf_part_delta(part_role, self.time_secs)
            .unwrap_or(Mat4::IDENTITY)
    }

    /// Evaluate the animated world-space matrix for `"right_hand"` or `"left_hand"` from the
    /// active glTF animation (or the weapon's `*_static.gltf` idle pose when not reloading/inspecting).
    #[inline]
    pub fn gltf_hand_world(&self, hand_role: &str) -> Option<Mat4> {
        if let Some(clip) = &self.active_clip
            && let Some(m) = clip.sample_gltf_node_world(hand_role, self.time_secs)
        {
            return Some(m);
        }
        self.idle_clip
            .as_ref()
            .and_then(|c| c.sample_gltf_node_world(hand_role, 0.0))
    }

    /// Advance animation clock by `dt_secs` and sample all bound bone tracks in-place.
    pub fn update(&mut self, dt_secs: f32, jammed: bool, model: &ModelGeometry) {
        if self.bone_transforms.len() != model.bones.len() {
            self.bone_transforms.resize(model.bones.len(), None);
        }
        for slot in &mut self.bone_transforms {
            *slot = None;
        }

        if let Some(clip) = &self.active_clip {
            let speed = if self.playback_speed > 0.01 {
                self.playback_speed
            } else {
                1.0
            };
            self.time_secs += dt_secs * speed;
            if clip.duration > 1e-4 {
                if clip.looping {
                    self.time_secs %= clip.duration;
                } else if self.time_secs >= clip.duration {
                    // Clip finished; return to idle (do NOT early-return before applying jammed bolt offset!).
                    self.active_slot = None;
                    self.active_clip = None;
                    self.bindings.clear();
                    self.time_secs = 0.0;
                }
            }

            if let Some(clip) = &self.active_clip {
                let t = self.time_secs;
                for &(bone_idx, track_idx) in &self.bindings {
                    if let Some(slot) = self.bone_transforms.get_mut(bone_idx as usize) {
                        *slot = Some(clip.tracks[track_idx].sample(t));
                    }
                }
            }
        }

        // Visual malfunction feedback: if jammed, offset bolt/slide bone partially back.
        if jammed {
            for (i, bone) in model.bones.iter().enumerate() {
                if bone.name.eq_ignore_ascii_case("bolt")
                    || bone.name.eq_ignore_ascii_case("slide")
                {
                    let entry = self.bone_transforms[i].get_or_insert_with(BoneTransform::default);
                    entry.translation.z += 1.6;
                }
            }
        }
    }
}

/// Damped spring-based procedural viewmodel & camera recoil motion.
#[derive(Clone, Debug)]
pub struct ProceduralMotion {
    /// Current ADS blend factor (`0.0` = hipfire, `1.0` = fully aimed).
    pub ads_alpha: f32,
    /// Target ADS state (`true` when aiming).
    pub aiming: bool,
    /// Smooth blend (`0.0..=1.0`) pulling the gun toward center-screen during inspect/reload
    /// so the weapon and both arms stay cleanly framed instead of clipping off the bottom-right.
    pub showcase_alpha: f32,
    /// Player-toggled weapon cant target (`-38.0` left, `0.0` upright, `+38.0` right) via Cant keybinds.
    pub cant_target_deg: f32,
    /// Smoothly interpolated current cant roll angle (degrees).
    pub cant_deg: f32,
    /// Recoil pitch kick (degrees, positive = muzzle up).
    pub recoil_pitch: f32,
    pub recoil_pitch_vel: f32,
    /// Recoil yaw sway (degrees).
    pub recoil_yaw: f32,
    pub recoil_yaw_vel: f32,
    /// Backward viewmodel Z-kick (blocks).
    pub recoil_kick_z: f32,
    pub recoil_kick_vel: f32,
    /// Continuous clock for subtle breathing/sway (seconds).
    pub breath_time: f32,
    /// Continuous walk-bob phase (radians) driven by player horizontal movement speed.
    pub walk_phase: f32,
    /// Smoothly blended walk-bob amplitude (`0.0` standing still -> `1.0` sprinting/walking).
    pub walk_blend: f32,
    /// Latest horizontal player speed (blocks/sec) fed from client tick.
    pub move_speed: f32,
    /// Remaining real upward camera pitch climb (degrees) to apply via `set_local_rotation`.
    pub pending_aim_pitch: f32,
    /// Remaining real horizontal camera yaw climb (degrees) to apply via `set_local_rotation`.
    pub pending_aim_yaw: f32,
    /// Deterministic PRNG state for subtle horizontal recoil alternation.
    rng_state: u32,
}

impl Default for ProceduralMotion {
    fn default() -> Self {
        Self {
            ads_alpha: 0.0,
            aiming: false,
            showcase_alpha: 0.0,
            cant_target_deg: 0.0,
            cant_deg: 0.0,
            recoil_pitch: 0.0,
            recoil_pitch_vel: 0.0,
            recoil_yaw: 0.0,
            recoil_yaw_vel: 0.0,
            recoil_kick_z: 0.0,
            recoil_kick_vel: 0.0,
            breath_time: 0.0,
            walk_phase: 0.0,
            walk_blend: 0.0,
            move_speed: 0.0,
            pending_aim_pitch: 0.0,
            pending_aim_yaw: 0.0,
            rng_state: 0x9E37_79B9,
        }
    }
}

impl ProceduralMotion {
    /// Inject a recoil impulse directly from `gun.fire` stats, scaled by mounted attachments.
    pub fn kick_recoil(&mut self, gun: &GunDef, att: AttachmentStats) {
        let ads_scale = 1.0 - self.ads_alpha * (1.0 - gun.fire.ads_recoil_scale);
        let pitch = gun.fire.recoil_pitch * ads_scale * att.recoil_pitch_scale;
        let yaw_sign = if self.next_rand_signed() >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let yaw = gun.fire.recoil_yaw * ads_scale * att.recoil_yaw_scale * yaw_sign;

        // Real persistent aim climb (e.g. KRISS Vector has pitch ~0.15 so virtually zero climb!).
        self.pending_aim_pitch += pitch;
        self.pending_aim_yaw += yaw * 0.55;

        // Secondary viewmodel kick + subtle camera punch.
        self.recoil_pitch_vel += pitch * 10.5;
        self.recoil_yaw_vel += yaw * 9.0;
        self.recoil_kick_vel +=
            (gun.fire.recoil_kick * 0.068 * ads_scale * att.recoil_pitch_scale).min(0.18) * 19.0;
    }

    /// Consume a smooth fraction of the pending real aim climb for this tick.
    /// Returns `(delta_yaw_deg, delta_pitch_up_deg)`.
    pub fn take_aim_climb(&mut self, dt_secs: f32) -> (f32, f32) {
        if self.pending_aim_pitch.abs() < 1e-4 && self.pending_aim_yaw.abs() < 1e-4 {
            self.pending_aim_pitch = 0.0;
            self.pending_aim_yaw = 0.0;
            return (0.0, 0.0);
        }
        // Exponential ease-out over ~60ms so recoil feels snappy rather than teleporting.
        let frac = 1.0 - (-28.0 * dt_secs).exp();
        let dp = self.pending_aim_pitch * frac;
        let dy = self.pending_aim_yaw * frac;
        self.pending_aim_pitch -= dp;
        self.pending_aim_yaw -= dy;
        (dy, dp)
    }

    /// Advance springs by `dt_secs` (called per tick or frame).
    pub fn step(&mut self, dt_secs: f32, ads_ticks: u8, showcase_active: bool, att: AttachmentStats) {
        let dt = dt_secs.clamp(0.001, 0.1);
        self.breath_time += dt;

        // Smooth exponential-like ADS transition (scaled by attachment weight/ergonomics).
        let ads_duration = ((ads_ticks.max(1) as f32) / 20.0) * att.ads_time_scale;
        let ads_rate = dt / ads_duration.max(0.04);
        if self.aiming {
            self.ads_alpha = (self.ads_alpha + ads_rate).min(1.0);
        } else {
            self.ads_alpha = (self.ads_alpha - ads_rate).max(0.0);
        }

        // Smoothly pull weapon slightly toward center-screen during inspect & reload animations.
        let showcase_rate = dt / 0.18;
        if showcase_active && !self.aiming {
            self.showcase_alpha = (self.showcase_alpha + showcase_rate).min(1.0);
        } else {
            self.showcase_alpha = (self.showcase_alpha - showcase_rate).max(0.0);
        }

        // Tactical walk-bob / weapon jiggle driven by player horizontal speed.
        let target_walk = (self.move_speed / 4.3).clamp(0.0, 1.35);
        let blend_rate = 1.0 - (-10.0 * dt).exp();
        self.walk_blend += (target_walk - self.walk_blend) * blend_rate;
        if self.walk_blend > 0.01 {
            self.walk_phase += dt * (7.2 + self.move_speed * 0.85);
        }

        // Smoothly interpolate player-toggled left/right weapon canting (`[ ` / ` ]` keybinds).
        let cant_blend = 1.0 - (-16.0 * dt).exp();
        self.cant_deg += (self.cant_target_deg - self.cant_deg) * cant_blend;
        if self.cant_deg.abs() < 0.05 && self.cant_target_deg == 0.0 {
            self.cant_deg = 0.0;
        }

        // Critically damped spring recovery (faster when ergonomic attachments are mounted).
        let rec = att.recoil_recovery_scale;
        step_spring(&mut self.recoil_pitch, &mut self.recoil_pitch_vel, 180.0 * rec, 22.0 * rec.sqrt(), dt);
        step_spring(&mut self.recoil_yaw, &mut self.recoil_yaw_vel, 160.0 * rec, 20.0 * rec.sqrt(), dt);
        step_spring(&mut self.recoil_kick_z, &mut self.recoil_kick_vel, 220.0 * rec, 26.0 * rec.sqrt(), dt);
    }

    /// Smoothstepped ADS factor for organic easing.
    #[inline]
    pub fn smooth_ads(&self) -> f32 {
        let t = self.ads_alpha;
        t * t * (3.0 - 2.0 * t)
    }

    /// Viewmodel translation offset (in blocks) in hand view space (+x right, +y up, -z forward).
    #[inline]
    pub fn viewmodel_translation(&self, gun: &GunDef, att: AttachmentStats) -> Vec3 {
        let ads = self.smooth_ads();
        let sc = self.showcase_alpha;
        let showcase = sc * sc * (3.0 - 2.0 * sc);

        let hip_pos = gun.ads.hip_offset;
        let showcase_pos = Vec3::new(0.04, hip_pos.y + 0.09, hip_pos.z - 0.04);
        let hip_framed = hip_pos.lerp(showcase_pos, showcase);

        let ads_pos = gun.ads.ads_offset
            + Vec3::new(
                (self.cant_deg / 38.0) * 0.045,
                att.ads_y_offset - (self.cant_deg.abs() / 38.0) * 0.025,
                att.ads_z_offset,
            );

        let breath_amp = (1.0 - ads * 0.85) * 0.0045;
        let breath = Vec3::new(
            (self.breath_time * 1.4).sin() * breath_amp * 0.6,
            (self.breath_time * 2.1).cos() * breath_amp,
            0.0,
        );

        let walk_amp = self.walk_blend * (1.0 - ads * 0.82) * att.walk_bob_scale;
        let walk_bob = Vec3::new(
            self.walk_phase.sin() * 0.020 * walk_amp,
            -(self.walk_phase.cos().abs()) * 0.018 * walk_amp,
            (self.walk_phase * 2.0).sin() * 0.008 * walk_amp,
        );

        let recoil_offset = Vec3::new(0.0, self.recoil_pitch * 0.0022, self.recoil_kick_z);
        hip_framed.lerp(ads_pos, ads) + breath + walk_bob + recoil_offset
    }

    /// Viewmodel Euler rotation in degrees `(pitch, yaw, roll)`.
    #[inline]
    pub fn viewmodel_rotation_deg(&self, att: AttachmentStats) -> Vec3 {
        let ads = self.smooth_ads();
        let hip_rot = Vec3::new(1.5, -2.5, self.cant_deg * 0.65);
        // Combine manual player canting keybinds with any optional config-driven `canted_roll_deg`.
        let ads_rot = Vec3::new(0.0, 0.0, self.cant_deg + att.canted_roll_deg);
        let base = hip_rot.lerp(ads_rot, ads);
        let walk_amp = self.walk_blend * (1.0 - ads * 0.82) * att.walk_bob_scale;
        let walk_rot = Vec3::new(
            (self.walk_phase * 2.0).cos() * 0.9 * walk_amp,
            self.walk_phase.sin() * 0.8 * walk_amp,
            -self.walk_phase.sin() * 1.8 * walk_amp,
        );
        base + walk_rot + Vec3::new(self.recoil_pitch * 1.4, self.recoil_yaw * 0.9, -self.recoil_yaw * 0.5)
    }

    /// Camera shake contribution `(pitch_deg, yaw_deg, roll_deg, offset_blocks)`.
    #[inline]
    pub fn camera_shake(&self) -> (f32, f32, f32, [f32; 3]) {
        (
            -self.recoil_pitch * 0.55,
            self.recoil_yaw * 0.45,
            -self.recoil_yaw * 0.25,
            [0.0, 0.0, self.recoil_kick_z * 0.25],
        )
    }

    /// Effective ADS zoom factor (`1.0` when hipfire, driven verbatim by config `zoom_fov` and `zoom_scale`).
    #[inline]
    pub fn zoom_factor(&self, gun: &GunDef, att: AttachmentStats) -> f32 {
        let ads = self.smooth_ads();
        let base = 1.0 / gun.ads.fov_scale.max(0.02);
        let target_zoom = (base * att.zoom_scale).max(1.0);
        1.0 + (target_zoom - 1.0) * ads
    }

    fn next_rand_signed(&mut self) -> f32 {
        // Fast xorshift32
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        ((x as f32) / (u32::MAX as f32)) * 2.0 - 1.0
    }
}

#[inline]
fn step_spring(pos: &mut f32, vel: &mut f32, stiffness: f32, damping: f32, dt: f32) {
    let accel = -stiffness * *pos - damping * *vel;
    *vel += accel * dt;
    *pos += *vel * dt;
    if pos.abs() < 1e-4 && vel.abs() < 1e-4 {
        *pos = 0.0;
        *vel = 0.0;
    }
}
