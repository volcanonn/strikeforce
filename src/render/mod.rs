//! Client-side first-person viewmodel state, Ready or Not tactical state, animation playback,
//! ADS zoom, and recoil.

pub mod animator;
mod attachments_3d;
pub mod casings;
pub mod hud;
pub mod icon;
pub mod mesh;

use std::sync::Arc;

use glam::{Mat4, Vec3};

use crate::gameplay::ammo::BulletType;
use crate::gameplay::ballistics::{GunSyncPacket, ShootPacket, SoundCueKind};
use crate::gameplay::items::GunItemState;
use crate::gameplay::{CompletedAction, FireOutcome, PendingAction, TacticalWeaponState};
use crate::pack::GunpackRegistry;
use crate::pack::model::{AnimationClip, BoneTransform, ModelGeometry};
use crate::pack::weapon::{ActionType, GunDef, GunId, PackFormat};

use self::animator::{AnimSlot, AnimationPlayer, ProceduralMotion};
pub use self::casings::WorldCasing;

/// Snapshot of polled client key & mouse states for one tick.
#[derive(Clone, Debug, Default)]
pub struct ClientInputs {
    pub playing: bool,
    pub ads_held: bool,
    pub fire_held: bool,
    pub reload: bool,
    pub unload: bool,
    pub mag_check: bool,
    pub clear_jam: bool,
    pub fire_mode: bool,
    pub attachments_key: bool,
    pub cant_left: bool,
    pub cant_right: bool,
    pub laser_toggle: bool,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub cam_pos: [f64; 3],
    pub cam_eye_height: f32,
    pub move_speed: f32,
    pub is_creative: bool,
    pub inventory_ammo: u32,
    pub loose_ammo_btype: BulletType,
    pub inventory_mags: Vec<(u16, Vec<BulletType>)>,
    /// World raycast distance (blocks) to the first solid surface along the laser sightline (`<= 64.0`).
    pub laser_hit_dist: f32,
    /// Exact world hit coordinates when the laser touches a surface (`None` when pointing into open sky).
    pub laser_hit_world: Option<[f64; 3]>,
    /// True when the local player is currently blinded by a flashbang (for Kill Feed `[FLASH]` tag).
    pub flashed: bool,
}

/// Output produced by one client tick (network packets to send + real aim climb).
#[derive(Clone, Debug, Default)]
pub struct TickActions {
    pub shoot: Option<ShootPacket>,
    pub sound: Option<SoundCueKind>,
    pub sync_packets: Vec<GunSyncPacket>,
    pub aim_climb_yaw: f32,
    pub aim_climb_pitch: f32,
}

/// Frame-rate render snapshot passed to `hand_drawn.rs`.
pub struct ViewmodelSnapshot {
    pub gun_id: u16,
    pub pack_index: u16,
    pub format: PackFormat,
    pub ads_alpha: f32,
    pub trans: Vec3,
    pub rot_deg: Vec3,
    pub fp_scale: Vec3,
    pub fp_rot_deg: Vec3,
    pub model: Arc<ModelGeometry>,
    /// Integer slot ID for the active body mesh (`0` = base gun body, `>= 1000` = equipped 3D gunskin).
    pub body_mesh_slot: u16,
    pub gltf_body_delta: Mat4,
    pub parts: Vec<(u16, Arc<ModelGeometry>, Mat4)>,
    /// Optional standalone 3D mounted optic mesh `(optic_slot_id, geometry, local_mount_transform)`.
    pub mounted_optic: Option<(u16, Arc<ModelGeometry>, Mat4)>,
    /// Exact transform in `center_shift` space locking the 3D red dot dead-center inside the mounted optic's glass window.
    pub optic_dot_mat: Option<Mat4>,
    /// Optional glowing 3D tactical laser beam RGB color (`0xRRGGBB`), diode transform, and wall-clipped length.
    pub laser_color: Option<u32>,
    pub laser_mount_mat: Option<Mat4>,
    pub laser_length: f32,
    /// True during reload, inspect, draw, jam clear, or attachment menu so the laser & star tilt freely with the gun!
    pub laser_free_aim: bool,
    pub right_hand_mat: Option<Mat4>,
    pub left_hand_mat: Option<Mat4>,
    pub arm_offset: Vec3,
    pub bone_transforms: Vec<Option<BoneTransform>>,
    /// Normalized Minecraft light level at the player's eyes (`0.14..=1.0`).
    pub light_level: f32,
    /// Whether to render dark tactical gloves (`true`) or classic bare hands (`false`).
    pub tactical_gloves: bool,
    /// True when the player is actively in-world (false when paused or in inventory/ESC menu).
    pub playing: bool,
    /// Random roll angle (radians) for the 1-frame muzzle flash star.
    pub muzzle_flash_roll: f32,
    /// Muzzle flash scale (`1.0` standard, `0.58` muzzle brake, `0.0` suppressor).
    pub muzzle_flash_scale: f32,
    /// Gun muzzle position in model texels (1/16 block units).
    pub muzzle_offset: Vec3,
    /// Sight-line offset in model texels (fallback if no optic model is mounted).
    pub sight_offset: Vec3,
    /// Extra reticle Y offset from equipped optic attachment config (`attachments.json`).
    pub reticle_y_offset: f32,
    /// True when a non-sniper `red_dot: true` optic is equipped.
    pub red_dot_active: bool,
    /// Configured viewmodel base FOV (degrees) and holo red-dot ADS visibility threshold from `settings.json`.
    pub viewmodel_fov_deg: f32,
    pub holo_dot_ads: f32,
    /// Monotonic flash counter so `hand_drawn.rs` triggers a 1-frame flash & 1px smoke.
    pub muzzle_flash_seq: u32,
    /// Player world position, eye height, and view angles for world-anchored smoke.
    pub cam_pos: [f64; 3],
    pub cam_eye_height: f32,
    pub cam_yaw_deg: f32,
    pub cam_pitch_deg: f32,
}

/// Client-side state for the active first-person gun viewmodel & tactical weapon mechanics.
pub struct ClientViewmodelState {
    pub active: bool,
    pub playing: bool,
    pub gun_id: Option<GunId>,
    pub active_hotbar_slot: Option<usize>,
    pub light_level: f32,
    pub tactical_gloves: bool,
    pub nvg_enabled: bool,
    pub laser_enabled: bool,
    pub lmb_held: bool,
    pub lmb_clicked: bool,
    pub rmb_held: bool,
    pub tactical: TacticalWeaponState,
    model: Option<Arc<ModelGeometry>>,
    part_models: Vec<(String, Arc<ModelGeometry>)>,
    ejection_port_local: Vec3,
    /// Per-frame smooth timer tracking procedural reload/cycle animations at native monitor refresh rate (60–240+ FPS)
    /// so guns without `.gltf` reload clips (like DB Short, Remington 870) never chop at 20 Hz!
    visual_action: PendingAction,
    visual_action_elapsed: f32,
    last_action_remaining: f32,
    pub animator: AnimationPlayer,
    pub motion: ProceduralMotion,
    pub muzzle_flash_roll: f32,
    pub muzzle_flash_seq: u32,
    pub casing_eject_seq: u32,
    pub casings: Vec<WorldCasing>,
    pub hitmarker_timer: f32,
    pub hitmarker_headshot: bool,
    pub attachment_menu_open: bool,
    pub attachment_cursor: usize,
    cam_pos: [f64; 3],
    cam_eye_height: f32,
    cam_yaw_deg: f32,
    cam_pitch_deg: f32,
    laser_hit_dist: f32,
    laser_hit_world: Option<[f64; 3]>,
    pending_sync: Vec<GunSyncPacket>,
    prev_fire: bool,
    prev_reload: bool,
    prev_unload: bool,
    prev_mag_check: bool,
    prev_clear_jam: bool,
    prev_fire_mode: bool,
    prev_attachments: bool,
    prev_cant_left: bool,
    prev_cant_right: bool,
    prev_laser_toggle: bool,
}

impl Default for ClientViewmodelState {
    fn default() -> Self {
        Self {
            active: false,
            playing: true,
            gun_id: None,
            active_hotbar_slot: None,
            light_level: 1.0,
            tactical_gloves: true,
            nvg_enabled: false,
            laser_enabled: true,
            lmb_held: false,
            lmb_clicked: false,
            rmb_held: false,
            tactical: TacticalWeaponState::default(),
            model: None,
            part_models: Vec::new(),
            ejection_port_local: Vec3::new(0.06, 0.04, -0.05),
            visual_action: PendingAction::None,
            visual_action_elapsed: 0.0,
            last_action_remaining: 0.0,
            animator: AnimationPlayer::default(),
            motion: ProceduralMotion::default(),
            muzzle_flash_roll: 0.0,
            muzzle_flash_seq: 0,
            casing_eject_seq: 0,
            casings: Vec::with_capacity(24),
            hitmarker_timer: 0.0,
            hitmarker_headshot: false,
            attachment_menu_open: false,
            attachment_cursor: 0,
            cam_pos: [0.0; 3],
            cam_eye_height: 1.62,
            cam_yaw_deg: 0.0,
            cam_pitch_deg: 0.0,
            laser_hit_dist: 14.0,
            laser_hit_world: None,
            pending_sync: Vec::new(),
            prev_fire: false,
            prev_reload: false,
            prev_unload: false,
            prev_mag_check: false,
            prev_clear_jam: false,
            prev_fire_mode: false,
            prev_attachments: false,
            prev_cant_left: false,
            prev_cant_right: false,
            prev_laser_toggle: false,
        }
    }
}

impl ClientViewmodelState {
    /// Update camera world position & angles at full render frame rate (60–240+ FPS)
    /// so world-space ejected casings and 1px muzzle smoke track smoothly with zero choppiness.
    pub fn update_frame_camera(&mut self, pos: [f64; 3], eye_height: f32, yaw_deg: f32, pitch_deg: f32) {
        self.cam_pos = pos;
        self.cam_eye_height = eye_height;
        self.cam_yaw_deg = yaw_deg;
        self.cam_pitch_deg = pitch_deg;
    }

    /// Update laser wall-hit distance & world contact point at full render frame rate (60–240+ FPS)
    /// so the 3×3 contact star stays locked pixel-for-pixel to the laser beam with zero 20 Hz lag!
    pub fn update_frame_laser_hit(&mut self, dist: f32, world_hit: Option<[f64; 3]>) {
        self.laser_hit_dist = dist.clamp(0.15, 64.0);
        self.laser_hit_world = world_hit;
    }

    /// Spawn one ejected 3D brass casing / red shotgun shell at the weapon's real ejection port in world space.
    fn spawn_world_casing(&mut self, gun: &GunDef) {
        casings::spawn_world_casing(
            &mut self.casings,
            &mut self.casing_eject_seq,
            gun,
            &self.motion,
            self.tactical.att_stats,
            self.ejection_port_local,
            self.cam_pos,
            self.cam_eye_height,
            self.cam_yaw_deg,
            self.cam_pitch_deg,
        );
    }

    fn current_slot_byte(&self) -> u8 {
        self.active_hotbar_slot
            .filter(|&s| s < 9)
            .map(|s| s as u8)
            .unwrap_or(0xFF)
    }

    fn build_save_state(&self, gun_id: GunId) -> GunSyncPacket {
        let has_mag = self.tactical.inserted_mag.is_some();
        let mag_rounds = self.tactical.inserted_mag.map(|m| m.rounds).unwrap_or(0);
        GunSyncPacket::SaveGunState {
            gun_id: gun_id.0,
            hotbar_slot: self.current_slot_byte(),
            has_mag,
            mag_rounds,
            chambered: self.tactical.chambered,
            jam: self.tactical.jam.to_u8(),
            attachments: self.tactical.equipped_attachments.clone(),
        }
    }

    fn push_save_state(&mut self, gun_id: GunId) {
        let pkt = self.build_save_state(gun_id);
        self.pending_sync.push(pkt);
    }

    fn play_sound_or_fallback(
        reg: &GunpackRegistry,
        gun: &GunDef,
        snd: Option<&str>,
        vol: f32,
        pitch: f32,
        fallback: SoundCueKind,
        actions: &mut TickActions,
    ) {
        let played = snd.is_some_and(|s| {
            crate::audio::play_pack_sound(reg, gun.pack_index, s, vol, pitch)
        });
        if !played {
            actions.sound = Some(fallback);
        }
    }

    /// Instant key handler invoked from `Hooks::screen_key_pressed_pre` while the attachment mod screen is open.
    /// Immediately queues a slot-tagged `SaveGunState` packet so attachment edits persist even if the player
    /// closes the menu and switches hotbar slots on the same tick!
    pub fn handle_attachment_key(&mut self, reg: &GunpackRegistry, key: &str) -> bool {
        if !self.attachment_menu_open {
            return false;
        }
        let (Some(gun_id), Some(gun)) = (self.gun_id, self.gun_id.and_then(|id| reg.gun(id))) else {
            return false;
        };
        let slots = hud::gun_attachment_slots(reg, gun);
        if slots.is_empty() {
            return false;
        }
        let n = slots.len();
        self.attachment_cursor %= n;
        match key {
            "key.keyboard.up" => {
                self.attachment_cursor = (self.attachment_cursor + n - 1) % n;
                if let Some(s) = gun.sounds.dry_fire.as_deref() {
                    let _ = crate::audio::play_pack_sound(reg, gun.pack_index, s, 0.55, 1.3);
                }
                true
            }
            "key.keyboard.down" => {
                self.attachment_cursor = (self.attachment_cursor + 1) % n;
                if let Some(s) = gun.sounds.dry_fire.as_deref() {
                    let _ = crate::audio::play_pack_sound(reg, gun.pack_index, s, 0.55, 1.3);
                }
                true
            }
            "key.keyboard.left" | "key.keyboard.right" => {
                let left = key == "key.keyboard.left";
                let (_, options) = &slots[self.attachment_cursor];
                let cur_pos = options
                    .iter()
                    .position(|id| self.tactical.equipped_attachments.iter().any(|e| e == id))
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let total = options.len() + 1;
                let next_pos = if left {
                    (cur_pos + total - 1) % total
                } else {
                    (cur_pos + 1) % total
                };
                self.tactical
                    .equipped_attachments
                    .retain(|id| !options.iter().any(|o| o == id));
                if next_pos > 0 {
                    self.tactical
                        .equipped_attachments
                        .push(options[next_pos - 1].clone());
                }
                self.tactical.recompute_attachments(reg, gun);
                self.push_save_state(gun_id);
                if let Some(s) = gun.sounds.dry_fire.as_deref() {
                    let _ = crate::audio::play_pack_sound(reg, gun.pack_index, s, 0.7, 1.15);
                }
                true
            }
            _ => false,
        }
    }

    /// Trigger the HUD hitmarker (white for body hit, red-gold for headshot).
    pub fn trigger_hitmarker(&mut self, headshot: bool) {
        self.hitmarker_timer = 0.14;
        self.hitmarker_headshot = headshot;
    }
    /// Equip a specific `GunId` from `registry`, restoring persisted item ammo state,
    /// starting the draw animation + draw lock, and setting Minecraft's item cooldown.
    pub fn equip(
        &mut self,
        reg: &GunpackRegistry,
        id: GunId,
        saved: Option<GunItemState>,
        hotbar_slot: Option<usize>,
    ) -> bool {
        let Some(gun) = reg.gun(id) else {
            return false;
        };
        let Ok(model) = reg.load_gun_model(id) else {
            return false;
        };

        let mut parts: Vec<(String, Arc<ModelGeometry>)> = Vec::new();
        let mut ejection_port = Vec3::new(0.06, 0.08, -0.05);
        if gun.format == PackFormat::TaCClassic {
            for (part_name, entry_path) in gun.assets.part_models.iter() {
                if let Some(geo) = reg.load_standalone_model(gun.pack_index, entry_path) {
                    if (part_name == "bolt" || part_name == "slide") && !geo.cuboids.is_empty() {
                        let mut sum = Vec3::ZERO;
                        let mut max_x = f32::NEG_INFINITY;
                        for c in geo.cuboids.iter() {
                            let mid = (c.from + c.to) * 0.5;
                            sum += mid;
                            max_x = max_x.max(c.from.x.max(c.to.x));
                        }
                        let avg = sum / (geo.cuboids.len() as f32);
                        ejection_port = Vec3::new(
                            (max_x - 8.0) / 16.0,
                            (avg.y - 8.0) / 16.0,
                            (avg.z - 8.0) / 16.0,
                        );
                    }
                    parts.push((part_name.clone(), geo));
                }
            }
        }

        // Determine draw duration directly from the gun's draw animation (fallback 0.45s).
        let draw_secs = AnimSlot::Draw
            .candidate_names()
            .iter()
            .find_map(|&cand| reg.load_gun_animation(id, cand).ok()?.first().cloned())
            .map(|c| if c.duration > 0.05 { c.duration } else { 0.45 })
            .unwrap_or(0.45);

        self.gun_id = Some(id);
        self.active_hotbar_slot = hotbar_slot;
        self.model = Some(model);
        self.part_models = parts;
        self.ejection_port_local = ejection_port;
        self.visual_action = PendingAction::None;
        self.visual_action_elapsed = 0.0;
        self.last_action_remaining = 0.0;
        self.motion.cant_target_deg = 0.0;
        self.motion.cant_deg = 0.0;
        self.active = true;
        self.lmb_held = false;
        self.lmb_clicked = false;
        self.rmb_held = false;
        self.attachment_menu_open = false;
        self.attachment_cursor = 0;
        self.prev_fire = false;
        self.prev_reload = false;
        self.motion.aiming = false;
        self.tactical.equip_gun(reg, gun, saved, draw_secs);
        self.animator.clear();

        let idle = AnimSlot::Idle
            .candidate_names()
            .iter()
            .find_map(|&cand| reg.load_gun_animation(id, cand).ok()?.first().cloned());
        self.animator.set_idle_clip(idle);
        self.play_slot(reg, AnimSlot::Draw);
        if let Some(snd) = gun.sounds.draw.as_deref() {
            let _ = crate::audio::play_pack_sound(reg, gun.pack_index, snd, 0.72, 1.0);
        }

        // Reset any previous reload cooldown and start ONE clean Minecraft draw cooldown!
        let draw_ticks = (draw_secs * 20.0).ceil() as i32;
        self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: draw_ticks });
        true
    }

    fn queue_cooldown(&mut self, pkt: GunSyncPacket) {
        self.pending_sync.retain(|p| {
            !matches!(
                p,
                GunSyncPacket::ClearCooldown | GunSyncPacket::SetCooldown { .. }
            )
        });
        self.pending_sync.push(pkt);
    }

    /// Synchronize the viewmodel with the real `strikeforce:gun` item held in the player's main hand.
    /// Automatically equips on gun/slot switch, cancels in-progress reloads, and resets Minecraft cooldowns.
    pub fn sync_held_item(
        &mut self,
        reg: &GunpackRegistry,
        held_gun_key: Option<&str>,
        saved_state: Option<GunItemState>,
        hotbar_slot: Option<usize>,
    ) {
        match held_gun_key {
            Some(key) => {
                if let Some(target_id) = reg.find_gun_id(key) {
                    let slot_changed =
                        hotbar_slot.is_some() && self.active_hotbar_slot != hotbar_slot;
                    if !self.active || self.gun_id != Some(target_id) || slot_changed {
                        let _ = self.equip(reg, target_id, saved_state, hotbar_slot);
                    }
                }
            }
            None => {
                if self.active || self.gun_id.is_some() {
                    self.active = false;
                    self.gun_id = None;
                    self.active_hotbar_slot = None;
                    self.tactical.cancel_action();
                    self.animator.clear();
                    self.motion.aiming = false;
                    self.lmb_held = false;
                    self.lmb_clicked = false;
                    self.rmb_held = false;
                    self.attachment_menu_open = false;
                    self.prev_fire = false;
                    self.prev_reload = false;
                    self.queue_cooldown(GunSyncPacket::ClearCooldown);
                }
            }
        }
    }

    /// Trigger a named animation slot at `speed` (`1.0` = normal), returning its effective duration.
    pub fn play_slot_speed(&mut self, reg: &GunpackRegistry, slot: AnimSlot, speed: f32) -> Option<f32> {
        let (Some(id), Some(model)) = (self.gun_id, self.model.as_ref()) else {
            return None;
        };
        for &candidate in slot.candidate_names() {
            if let Ok(clips) = reg.load_gun_animation(id, candidate) {
                let chosen: Option<AnimationClip> = clips
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(candidate))
                    .or_else(|| clips.first())
                    .cloned();
                if let Some(clip) = chosen {
                    let dur = self.animator.play_with_speed(slot, clip, model, speed);
                    return Some(dur);
                }
            }
        }
        None
    }

    /// Trigger a named animation slot at normal 1.0x speed.
    pub fn play_slot(&mut self, reg: &GunpackRegistry, slot: AnimSlot) -> Option<f32> {
        self.play_slot_speed(reg, slot, 1.0)
    }

    /// Process inputs & Ready or Not tactical mechanics on client tick (20 Hz).
    pub fn tick_inputs(&mut self, reg: &GunpackRegistry, inputs: ClientInputs) -> TickActions {
        let mut actions = TickActions::default();

        self.playing = inputs.playing;
        self.cam_pos = inputs.cam_pos;
        self.cam_eye_height = inputs.cam_eye_height;
        self.cam_yaw_deg = inputs.yaw_deg;
        self.cam_pitch_deg = inputs.pitch_deg;
        self.laser_hit_dist = inputs.laser_hit_dist.clamp(0.15, 64.0);
        self.laser_hit_world = inputs.laser_hit_world;
        if !inputs.playing {
            // Immediately stop walk bobbing & clear ALL input latches when opening inventory or ESC menu,
            // while STILL flushing any queued gun state sync packets so saves never stall!
            self.motion.aiming = false;
            self.motion.move_speed = 0.0;
            self.motion.walk_blend = 0.0;
            self.lmb_held = false;
            self.lmb_clicked = false;
            self.rmb_held = false;
            self.attachment_menu_open = false;
            self.prev_fire = false;
            self.prev_reload = false;
            self.prev_unload = false;
            self.prev_mag_check = false;
            self.prev_clear_jam = false;
            self.prev_fire_mode = false;
            self.prev_attachments = false;
            self.prev_cant_left = false;
            self.prev_cant_right = false;
            self.prev_laser_toggle = false;
            actions.sync_packets.append(&mut self.pending_sync);
            return actions;
        }

        let clicked = self.lmb_clicked;
        self.lmb_clicked = false;
        let fire_active = inputs.fire_held || clicked;
        let fire_edge = (inputs.fire_held && !self.prev_fire) || clicked;
        let reload_edge = inputs.reload && !self.prev_reload;
        let unload_edge = inputs.unload && !self.prev_unload;
        let mag_check_edge = inputs.mag_check && !self.prev_mag_check;
        let clear_jam_edge = inputs.clear_jam && !self.prev_clear_jam;
        let fire_mode_edge = inputs.fire_mode && !self.prev_fire_mode;
        let att_edge = inputs.attachments_key && !self.prev_attachments;
        let cant_left_edge = inputs.cant_left && !self.prev_cant_left;
        let cant_right_edge = inputs.cant_right && !self.prev_cant_right;
        let laser_toggle_edge = inputs.laser_toggle && !self.prev_laser_toggle;

        self.prev_fire = inputs.fire_held;
        self.prev_reload = inputs.reload;
        self.prev_unload = inputs.unload;
        self.prev_mag_check = inputs.mag_check;
        self.prev_clear_jam = inputs.clear_jam;
        self.prev_fire_mode = inputs.fire_mode;
        self.prev_attachments = inputs.attachments_key;
        self.prev_cant_left = inputs.cant_left;
        self.prev_cant_right = inputs.cant_right;
        self.prev_laser_toggle = inputs.laser_toggle;

        if !self.active {
            self.motion.aiming = false;
            actions.sync_packets.append(&mut self.pending_sync);
            return actions;
        }

        let Some(gun_id) = self.gun_id else {
            actions.sync_packets.append(&mut self.pending_sync);
            return actions;
        };
        let Some(gun) = reg.gun(gun_id) else {
            actions.sync_packets.append(&mut self.pending_sync);
            return actions;
        };

        const DT_TICK: f32 = 1.0 / 20.0;
        self.tactical.sync_inventory_ammo(
            gun,
            inputs.is_creative,
            inputs.inventory_ammo,
            inputs.loose_ammo_btype,
            &inputs.inventory_mags,
        );
        if let Some(done) = self.tactical.step(DT_TICK, &reg.settings) {
            let has_mag = self.tactical.inserted_mag.is_some();
            let cur_mag = self.tactical.inserted_mag.map(|m| m.rounds).unwrap_or(0);
            let slot_byte = self.current_slot_byte();
            match done {
                CompletedAction::DrawDone => {}
                CompletedAction::CycleEject => {
                    // Bolt-action / pump-action casing ejection mid-stroke!
                    self.spawn_world_casing(gun);
                }
                CompletedAction::CycleDone => {
                    self.pending_sync.push(GunSyncPacket::SaveGunState {
                        gun_id: gun_id.0,
                        hotbar_slot: slot_byte,
                        has_mag,
                        mag_rounds: cur_mag,
                        chambered: self.tactical.chambered,
                        jam: self.tactical.jam.to_u8(),
                        attachments: self.tactical.equipped_attachments.clone(),
                    });
                }
                CompletedAction::ShellLoaded {
                    consumed_ammo,
                    continuing,
                } => {
                    // Persist each inserted shell immediately and play crisp shell-click sound!
                    let eff_cap = self.tactical.mag_capacity.max(1);
                    self.pending_sync.push(GunSyncPacket::ReloadCommit {
                        gun_id: gun_id.0,
                        hotbar_slot: slot_byte,
                        has_mag: true,
                        mag_rounds: cur_mag,
                        chambered: self.tactical.chambered,
                        consume_ammo: consumed_ammo,
                        mag_op: 0,
                        had_old_mag: true,
                        old_mag_rounds: 0,
                        mag_cap: eff_cap,
                    });
                    if continuing {
                        let cd = (self.tactical.action_total * 20.0).ceil() as i32;
                        self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: cd });
                        let _ = self.play_slot_speed(
                            reg,
                            AnimSlot::ReloadLoop,
                            self.tactical.att_stats.reload_speed_scale,
                        );
                    } else {
                        let _ = self.play_slot_speed(
                            reg,
                            AnimSlot::ReloadEnd,
                            self.tactical.att_stats.reload_speed_scale,
                        );
                    }
                    Self::play_sound_or_fallback(
                        reg,
                        gun,
                        gun.sounds.reload_tactical.as_deref().or(gun.sounds.dry_fire.as_deref()),
                        0.65,
                        1.25,
                        SoundCueKind::ReloadTactical,
                        &mut actions,
                    );
                }
                CompletedAction::Reloaded {
                    consumed_ammo,
                    mag_op,
                    had_old_mag,
                    old_mag_rounds,
                } => {
                    let eff_cap = self
                        .tactical
                        .inserted_mag
                        .map(|m| m.capacity)
                        .unwrap_or_else(|| {
                            self.tactical
                                .att_stats
                                .effective_mag_capacity(gun.reload.mag_capacity)
                        });
                    self.pending_sync.push(GunSyncPacket::ReloadCommit {
                        gun_id: gun_id.0,
                        hotbar_slot: slot_byte,
                        has_mag,
                        mag_rounds: cur_mag,
                        chambered: self.tactical.chambered,
                        consume_ammo: consumed_ammo,
                        mag_op,
                        had_old_mag,
                        old_mag_rounds,
                        mag_cap: eff_cap,
                    });
                }
                CompletedAction::JamCleared { ejected_casing } => {
                    if ejected_casing {
                        self.spawn_world_casing(gun);
                    }
                    self.push_save_state(gun_id);
                }
            }
        }
        self.motion.move_speed = inputs.move_speed;

        // Toggle live Weapon Attachment Customization Menu (`[Z]`).
        if att_edge && self.tactical.action == PendingAction::None {
            self.attachment_menu_open = !self.attachment_menu_open;
            actions.sound = Some(SoundCueKind::DryClick);
        }

        // Toggle mounted Visible / IR Tactical Laser ON/OFF (`[L]`).
        if laser_toggle_edge && self.tactical.att_stats.laser_color.is_some() {
            self.laser_enabled = !self.laser_enabled;
            let pitch = if self.laser_enabled { 1.48 } else { 1.08 };
            Self::play_sound_or_fallback(
                reg,
                gun,
                gun.sounds.dry_fire.as_deref(),
                0.55,
                pitch,
                SoundCueKind::DryClick,
                &mut actions,
            );
        }

        // While the Attachment Menu mod screen is open, keep ADS off and flush any attachment sync packets.
        if self.attachment_menu_open {
            self.motion.aiming = false;
            actions.sync_packets.append(&mut self.pending_sync);
            let (dyaw, dpitch) = self.motion.take_aim_climb(DT_TICK);
            actions.aim_climb_yaw = dyaw;
            actions.aim_climb_pitch = dpitch;
            return actions;
        }

        // Manual weapon canting keybinds (`[` = Cant Left, `]` = Cant Right; press again to return upright).
        let cant_deg = reg.settings.cant_angle_deg;
        if cant_left_edge {
            self.motion.cant_target_deg = if self.motion.cant_target_deg > 1.0 { 0.0 } else { cant_deg };
        } else if cant_right_edge {
            self.motion.cant_target_deg = if self.motion.cant_target_deg < -1.0 { 0.0 } else { -cant_deg };
        }

        // ADS only while not drawing, cycling, reloading, or clearing a jam.
        self.motion.aiming = inputs.ads_held && self.tactical.action == PendingAction::None;

        if fire_mode_edge {
            self.tactical.cycle_fire_mode(gun);
            Self::play_sound_or_fallback(
                reg,
                gun,
                gun.sounds.dry_fire.as_deref(),
                0.6,
                1.25,
                SoundCueKind::DryClick,
                &mut actions,
            );
        } else if clear_jam_edge {
            if self.tactical.jam.is_jammed() && self.tactical.action == PendingAction::None {
                let anim_dur = self
                    .play_slot_speed(reg, AnimSlot::ClearJam, 1.0)
                    .or_else(|| self.play_slot_speed(reg, AnimSlot::Bolt, 1.0))
                    .or_else(|| self.play_slot_speed(reg, AnimSlot::ReloadEmpty, 2.0))
                    .or_else(|| self.play_slot_speed(reg, AnimSlot::ReloadTactical, 2.0));
                if let Some(cd_ticks) = self.tactical.start_clear_jam(gun, anim_dur) {
                    self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: cd_ticks });
                    Self::play_sound_or_fallback(
                        reg,
                        gun,
                        gun.sounds.bolt_rack.as_deref(),
                        0.85,
                        1.0,
                        SoundCueKind::ClearJam,
                        &mut actions,
                    );
                }
            }
        } else if unload_edge {
            if let Some(cd_ticks) = self.tactical.start_unload(gun, &reg.settings) {
                self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: cd_ticks });
                Self::play_sound_or_fallback(
                    reg,
                    gun,
                    gun.sounds.reload_tactical.as_deref().or(gun.sounds.dry_fire.as_deref()),
                    0.72,
                    1.15,
                    SoundCueKind::ReloadTactical,
                    &mut actions,
                );
            }
        } else if reload_edge {
            if let Some((is_speed, is_empty)) = self.tactical.peek_reload(gun) {
                let speed = (if is_speed {
                    1.0 / gun.reload.speed_reload_scale.max(0.05)
                } else {
                    1.0
                }) * self.tactical.att_stats.reload_speed_scale;
                let is_tube_shell = gun.feed_mode == crate::pack::weapon::FeedMode::Shell
                    && gun.reload.mag_capacity > 1
                    && !matches!(gun.action_type, ActionType::Break | ActionType::Revolver);
                let anim_dur = if is_tube_shell {
                    self.play_slot_speed(reg, AnimSlot::ReloadIntro, speed)
                        .or_else(|| self.play_slot_speed(reg, AnimSlot::ReloadLoop, speed))
                } else {
                    let slot = if is_empty {
                        AnimSlot::ReloadEmpty
                    } else {
                        AnimSlot::ReloadTactical
                    };
                    self.play_slot_speed(reg, slot, speed)
                };
                let spent_to_eject = self.tactical.spent_shells;
                let cd_ticks = self
                    .tactical
                    .start_reload(gun, &reg.settings, is_speed, is_empty, anim_dur);
                // Break-action double-barrel shotguns eject ONLY the actual spent shells fired (`0..=2`)!
                if gun.action_type == ActionType::Break {
                    for _ in 0..spent_to_eject {
                        self.spawn_world_casing(gun);
                    }
                }
                self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: cd_ticks });
                let (snd_ref, fb) = if is_empty {
                    (gun.sounds.reload_empty.as_deref(), SoundCueKind::ReloadEmpty)
                } else {
                    (gun.sounds.reload_tactical.as_deref(), SoundCueKind::ReloadTactical)
                };
                Self::play_sound_or_fallback(reg, gun, snd_ref, 0.82, speed, fb, &mut actions);
            } else if let Some(cd_ticks) = self.tactical.start_unload(gun, &reg.settings) {
                // No spare mag available: pressing Reload ejects the inserted mag into inventory so you can repack it!
                self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: cd_ticks });
                Self::play_sound_or_fallback(
                    reg,
                    gun,
                    gun.sounds.reload_tactical.as_deref().or(gun.sounds.dry_fire.as_deref()),
                    0.72,
                    1.15,
                    SoundCueKind::ReloadTactical,
                    &mut actions,
                );
            }
        } else if mag_check_edge {
            self.tactical.request_mag_check();
            self.play_slot(reg, AnimSlot::Inspect);
            if let Some(snd) = gun.sounds.inspect.as_deref() {
                let _ = crate::audio::play_pack_sound(reg, gun.pack_index, snd, 0.72, 1.0);
            }
        } else if fire_active {
            let ads_alpha = self.motion.smooth_ads();
            let was_shell_reload = self.tactical.action == PendingAction::ShellReload;
            match self.tactical.try_fire(gun, &reg.settings, ads_alpha, inputs.move_speed, fire_edge) {
                FireOutcome::Fired { spread_deg } => {
                    if self.animator.active_slot() == Some(AnimSlot::Inspect) {
                        self.animator.stop_active();
                    }
                    if was_shell_reload {
                        self.queue_cooldown(GunSyncPacket::ClearCooldown);
                    }
                    let att_stats = self.tactical.att_stats;
                    let silenced = att_stats.silenced;
                    self.motion.kick_recoil(gun, att_stats);
                    if att_stats.muzzle_flash_scale > 0.05 {
                        self.muzzle_flash_seq = self.muzzle_flash_seq.wrapping_add(1);
                        self.muzzle_flash_roll =
                            (self.muzzle_flash_seq as f32 * 2.39996) % std::f32::consts::TAU;
                    }
                    // Self-loading guns eject immediately; Bolt & Pump eject mid-stroke;
                    // Break-action, Revolver, and single-shot launchers (`mag_capacity <= 1`) do not auto-eject brass on trigger pull!
                    if gun.action_type == ActionType::Auto && gun.reload.mag_capacity > 1 {
                        self.spawn_world_casing(gun);
                        self.play_slot(reg, AnimSlot::Shoot);
                    } else if matches!(gun.action_type, ActionType::Break | ActionType::Revolver)
                        || gun.reload.mag_capacity <= 1
                    {
                        self.play_slot(reg, AnimSlot::Shoot);
                    } else {
                        let anim_dur = self.play_slot(reg, AnimSlot::Bolt);
                        if let Some(d) = anim_dur
                            && d > 0.05
                        {
                            self.tactical.action_remaining = d.max(0.05);
                            self.tactical.action_total = self.tactical.action_remaining;
                        }
                        let cd_ticks = (self.tactical.action_total * 20.0).ceil() as i32;
                        self.queue_cooldown(GunSyncPacket::SetCooldown { ticks: cd_ticks });
                        if let Some(bsnd) = gun.sounds.bolt_rack.as_deref() {
                            let _ =
                                crate::audio::play_pack_sound(reg, gun.pack_index, bsnd, 0.8, 1.0);
                        }
                    }

                    let pitch_var =
                        0.97 + (((self.muzzle_flash_seq.wrapping_add(self.casing_eject_seq)) % 7) as f32) * 0.01;
                    let fire_snd = if silenced {
                        gun.sounds
                            .silenced_fire
                            .as_deref()
                            .or(gun.sounds.fire.as_deref())
                    } else {
                        gun.sounds.fire.as_deref()
                    };
                    let vol = att_stats.fire_volume_scale;
                    if let Some(snd) = fire_snd {
                        let _ = crate::audio::play_pack_sound(
                            reg,
                            gun.pack_index,
                            snd,
                            vol,
                            pitch_var,
                        );
                    }

                    let has_mag = self.tactical.inserted_mag.is_some();
                    let cur_mag = self.tactical.inserted_mag.map(|m| m.rounds).unwrap_or(0);
                    actions.shoot = Some(ShootPacket {
                        gun_id: gun_id.0,
                        yaw_deg: inputs.yaw_deg,
                        pitch_deg: inputs.pitch_deg,
                        spread_deg,
                        ads: ads_alpha > 0.5,
                        has_mag,
                        mag_rounds: cur_mag,
                        chambered: self.tactical.chambered,
                        falloff_range_scale: att_stats.falloff_range_scale,
                        flashed: inputs.flashed,
                    });
                }
                FireOutcome::Jammed(_kind) => {
                    self.push_save_state(gun_id);
                    Self::play_sound_or_fallback(
                        reg,
                        gun,
                        gun.sounds.dry_fire.as_deref(),
                        0.85,
                        0.85,
                        SoundCueKind::DryClick,
                        &mut actions,
                    );
                }
                FireOutcome::DryClick(_) => {
                    Self::play_sound_or_fallback(
                        reg,
                        gun,
                        gun.sounds.dry_fire.as_deref(),
                        0.7,
                        1.0,
                        SoundCueKind::DryClick,
                        &mut actions,
                    );
                }
                FireOutcome::Busy => {}
            }
        }

        actions.sync_packets.append(&mut self.pending_sync);
        let (dyaw, dpitch) = self.motion.take_aim_climb(DT_TICK);
        actions.aim_climb_yaw = dyaw;
        actions.aim_climb_pitch = dpitch;
        actions
    }

    /// Advance ADS, recoil springs, and skeletal animation smoothly at native frame rate (60-240+ FPS)
    /// and produce a render snapshot for `hand_drawn.rs`.
    pub fn step_and_snapshot(
        &mut self,
        reg: &GunpackRegistry,
        dt_secs: f32,
    ) -> Option<ViewmodelSnapshot> {
        let step_dt = if self.playing { dt_secs } else { 0.0 };
        self.hitmarker_timer = (self.hitmarker_timer - dt_secs).max(0.0);
        // Always step in-flight world casings even after unequipping a gun so they never freeze mid-air!
        casings::step_world_casings(&mut self.casings, step_dt);

        if !self.active {
            return None;
        }
        let gun_id = self.gun_id?;
        let gun = reg.gun(gun_id)?;
        let model = self.model.as_ref()?;

        let showcase_active = self.attachment_menu_open
            || matches!(
                self.animator.active_slot(),
                Some(
                    AnimSlot::Inspect
                        | AnimSlot::ReloadTactical
                        | AnimSlot::ReloadEmpty
                        | AnimSlot::ReloadIntro
                        | AnimSlot::ReloadLoop
                        | AnimSlot::ReloadEnd
                        | AnimSlot::ClearJam
                )
            );
        if step_dt > 0.0 {
            self.motion
                .step(step_dt, gun.ads.ads_ticks, showcase_active, self.tactical.att_stats);
            self.animator
                .update(step_dt, self.tactical.jam.is_jammed(), model);
        }

        // Hide the 3D gun body when fully zoomed into an optical scope so the barrel never clips the lens.
        // Scoping is ALWAYS driven purely by whether an equipped optic has `scoped_override: true`!
        let scoped = self.tactical.att_stats.scoped_override;
        if scoped && self.motion.smooth_ads() > reg.settings.scope_hide_ads {
            return None;
        }

        // Advance smooth per-frame procedural action clock (at full monitor refresh rate, NEVER 20 Hz!).
        if self.tactical.action != self.visual_action
            || self.tactical.action_remaining > self.last_action_remaining + 0.01
        {
            self.visual_action = self.tactical.action;
            self.visual_action_elapsed =
                (self.tactical.action_total - self.tactical.action_remaining).max(0.0);
        } else if step_dt > 0.0 && self.tactical.action != PendingAction::None {
            self.visual_action_elapsed =
                (self.visual_action_elapsed + step_dt).min(self.tactical.action_total);
        }
        self.last_action_remaining = self.tactical.action_remaining;

        // Smooth procedural progress `0.0..=1.0` interpolated at native render FPS!
        let smooth_prog = if self.tactical.action_total > 0.01 {
            (self.visual_action_elapsed / self.tactical.action_total).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Procedural bolt-action / pump-action viewmodel cant + slide stroke for guns without a _bolt.gltf!
        let mut extra_rot = Vec3::ZERO;
        let mut bolt_cycle_shift = 0.0_f32;
        if let PendingAction::CycleAction { .. } = self.tactical.action
            && self.tactical.action_total > 0.05
        {
            let pulse = (smooth_prog * std::f32::consts::PI).sin();
            bolt_cycle_shift = pulse * 0.14;
            if self.animator.active_slot() != Some(AnimSlot::Bolt) {
                extra_rot = match gun.action_type {
                    ActionType::Bolt => Vec3::new(pulse * 7.0, -pulse * 6.0, -pulse * 16.0),
                    ActionType::Pump => Vec3::new(pulse * 11.0, 0.0, pulse * 5.0),
                    ActionType::Auto | ActionType::Break | ActionType::Revolver => Vec3::ZERO,
                };
            }
        }
        // Procedural reload / unload / jam-clear tilt for guns without `.gltf` reload clips!
        let mut extra_trans = Vec3::ZERO;
        let mut break_barrel_open = 0.0_f32;
        if self.animator.active_slot().is_none()
            && self.tactical.action != PendingAction::None
            && self.tactical.action_total > 0.05
        {
            let pulse = (smooth_prog * std::f32::consts::PI).sin();
            match self.tactical.action {
                PendingAction::TacticalReload
                | PendingAction::SpeedReload
                | PendingAction::ClearJam => {
                    extra_rot += Vec3::new(pulse * 18.0, pulse * 14.0, -pulse * 24.0);
                    extra_trans += Vec3::new(-pulse * 0.04, -pulse * 0.09, pulse * 0.03);
                    if gun.action_type == ActionType::Break {
                        break_barrel_open = pulse;
                    }
                }
                PendingAction::ShellReload => {
                    if gun.action_type == ActionType::Break {
                        extra_rot += Vec3::new(pulse * 10.0, pulse * 8.0, -pulse * 14.0);
                        extra_trans += Vec3::new(0.0, -pulse * 0.04, 0.0);
                        break_barrel_open = pulse;
                    } else {
                        extra_rot += Vec3::new(pulse * 22.0, -pulse * 8.0, -pulse * 28.0);
                        extra_trans += Vec3::new(0.0, -pulse * 0.06, 0.0);
                    }
                }
                PendingAction::UnloadMag => {
                    extra_rot += Vec3::new(pulse * 12.0, pulse * 16.0, -pulse * 18.0);
                    extra_trans += Vec3::new(0.0, -pulse * 0.05, 0.0);
                }
                _ => {}
            }
        }
        if self.attachment_menu_open {
            extra_rot += Vec3::new(-4.0, 26.0, -6.0);
        }

        let att = self.tactical.att_stats;
        // Resolve active 3D sub-models, replaced default parts, mounted standalone optic, and 3D gunskin!
        let attachments_3d::ResolvedAttachments3D {
            body_model,
            body_mesh_slot,
            gltf_body_delta,
            parts,
            mounted_optic,
            optic_dot_mat,
            optic_ads_y_lift,
            laser_mount_mat,
        } = attachments_3d::resolve_attachments_3d(
            reg,
            gun,
            model,
            &self.part_models,
            &self.tactical,
            &self.animator,
            att,
            self.motion.smooth_ads(),
            bolt_cycle_shift,
            break_barrel_open,
        );

        let right_hand_mat = self.animator.gltf_hand_world("right_hand");
        let left_hand_mat = self.animator.gltf_hand_world("left_hand");

        let ir_vision_active = self.nvg_enabled
            || (att.ir_vision && self.motion.smooth_ads() > reg.settings.scope_hide_ads);
        let visible_laser_color = if !self.laser_enabled || (att.laser_ir_only && !ir_vision_active) {
            None
        } else {
            att.laser_color
        };

        let laser_free_aim = self.attachment_menu_open
            || self.tactical.action != PendingAction::None
            || self
                .animator
                .active_slot()
                .is_some_and(|s| !matches!(s, AnimSlot::Idle | AnimSlot::Shoot));

        Some(ViewmodelSnapshot {
            gun_id: gun_id.0 as u16,
            pack_index: gun.pack_index,
            format: gun.format,
            ads_alpha: self.motion.smooth_ads(),
            trans: self.motion.viewmodel_translation(gun, att)
                + extra_trans
                + Vec3::new(0.0, optic_ads_y_lift, 0.0),
            rot_deg: self.motion.viewmodel_rotation_deg(att) + extra_rot,
            fp_scale: gun.ads.fp_scale,
            fp_rot_deg: gun.ads.fp_rotation,
            model: body_model,
            body_mesh_slot,
            gltf_body_delta,
            parts,
            mounted_optic,
            optic_dot_mat,
            laser_color: visible_laser_color,
            laser_mount_mat,
            laser_length: self.laser_hit_dist,
            laser_free_aim,
            right_hand_mat,
            left_hand_mat,
            arm_offset: gun.ads.arm_offset,
            bone_transforms: self.animator.bone_transforms.clone(),
            light_level: self.light_level,
            tactical_gloves: self.tactical_gloves,
            playing: self.playing,
            muzzle_flash_roll: self.muzzle_flash_roll,
            muzzle_flash_scale: att.muzzle_flash_scale,
            muzzle_offset: gun.ads.muzzle_offset,
            sight_offset: gun.ads.sight_offset,
            reticle_y_offset: att.reticle_y_offset,
            red_dot_active: att.red_dot && !scoped,
            viewmodel_fov_deg: reg.settings.viewmodel_fov_deg,
            holo_dot_ads: reg.settings.holo_dot_ads,
            muzzle_flash_seq: self.muzzle_flash_seq,
            cam_pos: self.cam_pos,
            cam_eye_height: self.cam_eye_height,
            cam_yaw_deg: self.cam_yaw_deg,
            cam_pitch_deg: self.cam_pitch_deg,
        })
    }

    /// Snapshot world-space laser FX `(scoped_beam, contact_star_world, rgb)` for `world_drawn.rs`:
    /// - `scoped_beam`: visible when zoomed into a magnified scope (where the 3D gun viewmodel is hidden).
    /// - `contact_star_world`: 3×3 pixel `+` star at the exact surface contact point for BOTH normal
    ///   and IR lasers (omitted completely when the laser does not touch any surface!).
    pub fn snapshot_laser_world_fx(
        &self,
        reg: &GunpackRegistry,
    ) -> Option<(Option<([f64; 3], [f64; 3])>, Option<[f64; 3]>, [f32; 3])> {
        if !self.active || !self.playing || !self.laser_enabled {
            return None;
        }
        let att = self.tactical.att_stats;
        let rgb_hex = att.laser_color?;
        let scoped_hidden =
            att.scoped_override && self.motion.smooth_ads() > reg.settings.scope_hide_ads;
        let ir_vision_active = self.nvg_enabled || (att.ir_vision && scoped_hidden);
        if att.laser_ir_only && !ir_vision_active {
            return None;
        }

        let scoped_beam = if scoped_hidden {
            let (right, up, fwd) = crate::math::camera_basis(self.cam_yaw_deg, self.cam_pitch_deg);
            let fwd_d = fwd.as_dvec3();
            let right_d = right.as_dvec3();
            let up_d = up.as_dvec3();
            // `self.cam_pos` from `host.camera()` is ALREADY at eye level (do NOT add `cam_eye_height`!).
            let eye = glam::DVec3::new(self.cam_pos[0], self.cam_pos[1], self.cam_pos[2]);
            let dist = self.laser_hit_dist.clamp(0.4, 64.0) as f64;
            let start = eye + fwd_d * 0.45 + right_d * 0.085 - up_d * 0.095;
            let end = self
                .laser_hit_world
                .unwrap_or([eye.x + fwd_d.x * dist, eye.y + fwd_d.y * dist, eye.z + fwd_d.z * dist]);
            Some(([start.x, start.y, start.z], end))
        } else {
            None
        };

        let contact_star = self.laser_hit_world;
        if scoped_beam.is_none() && contact_star.is_none() {
            return None;
        }

        let rgb = [
            ((rgb_hex >> 16) & 0xFF) as f32 / 255.0,
            ((rgb_hex >> 8) & 0xFF) as f32 / 255.0,
            (rgb_hex & 0xFF) as f32 / 255.0,
        ];
        Some((scoped_beam, contact_star, rgb))
    }

    /// Current ADS zoom parameters for `Hooks::zoom`, or `None` when not aiming.
    pub fn zoom_view(&self, reg: &GunpackRegistry) -> Option<mod_api::Zoom> {
        if !self.active || self.motion.ads_alpha <= 0.01 {
            return None;
        }
        let gun: &GunDef = self.gun_id.and_then(|id| reg.gun(id))?;
        let factor = self.motion.zoom_factor(gun, self.tactical.att_stats);
        Some(mod_api::Zoom {
            factor,
            smooth: true,
            turn: 1.0 / factor,
        })
    }
}
