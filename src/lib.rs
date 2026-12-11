//! Minecraft: Strike Force — Native Rust gunpack loader, textured `wgpu` 3D skeletal viewmodel renderer,
//! and Ready or Not–style tactical firearm engine for Horizon.

pub mod audio;
pub mod gameplay;
pub mod math;
pub mod pack;
pub mod render;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use mod_api::{
    self, ArmPose, BlockPart, BuildCreativeModeTabContentsEvent, CameraShakeEvent, ClientHost,
    ClientTickPostEvent, ClipBlock, ClipFluid, EffectKey, EntityTypeKey, EquipmentSlot, Flow,
    GetArmPoseEvent, GuiLayerPreEvent, Hand, Hooks, HostSide, InteractionResult,
    ItemDecorationsEvent, ItemKey, ItemPart, ItemStackedOnOtherEvent, ItemTooltipEvent,
    KeyConflictContext, KeyRegistration, LoopContext, MouseButtonPreEvent, ParticleKey, PayloadId,
    PlayerLoggedInEvent, RegisterCommandsEvent, Registrar, RegistrationContext, RenderGuiPostEvent,
    RenderHandEvent, RunModCommandEvent, ScreenKeyPressedPreEvent, ScreenRenderPostEvent,
    ServerHost, ServerTickEvent, SettingSpec, ShouldCauseReequipAnimationEvent, SoundSource, Text,
    ToClient, ToServer, UseItemEvent, UseItemOnEvent, UseWithoutItemEvent, ZoomEvent,
};

use crate::gameplay::ammo::BulletType;
use crate::gameplay::ballistics::{
    BallisticFxKeys, GunSyncPacket, HitFeedback, ShootPacket, SoundCueKind,
    handle_server_gun_sync, handle_server_shot, handle_server_sound_cue,
};
use crate::gameplay::items::{
    ammo_key_from_stack, ammo_type_from_stack, append_item_tooltip, bundle_pack_into_mag,
    count_inventory_ammo, gun_key_from_stack, gun_state_from_stack, mag_state_from_stack,
    populate_creative_tab, repack_held_magazine,
};
use crate::pack::sync::ConfigBundle;
use crate::pack::weapon::ModSettings;
use crate::pack::{GunpackRegistry, LoadReport};
use crate::render::{ClientInputs, ClientViewmodelState, ViewmodelSnapshot};

/// Mod identifier used for key mappings, settings, and network payloads.
pub const MOD_ID: &str = "strikeforce";

/// Default directory (relative to the game/instance working directory) where users drop
/// TaCZ `.zip` gunpacks or TaC/TaCZ `.jar` files.
pub const GUNPACKS_DIR: &str = "gunpacks";

const KEY_FIRE: &str = "fire";
const KEY_ADS: &str = "ads";
const KEY_RELOAD: &str = "reload";
const KEY_UNLOAD: &str = "unload";
const KEY_MAG_CHECK: &str = "mag_check";
const KEY_CLEAR_JAM: &str = "clear_jam";
const KEY_FIRE_MODE: &str = "fire_mode";
const KEY_ATTACHMENTS: &str = "attachments";
const KEY_CANT_LEFT: &str = "cant_left";
const KEY_CANT_RIGHT: &str = "cant_right";
const KEY_NVG: &str = "nvg";
const KEY_LASER_TOGGLE: &str = "laser_toggle";
const SETTING_TACTICAL_GLOVES: &str = "tactical_gloves";

fn parse_mouse_button(key_name: &str) -> Option<i32> {
    match key_name {
        "key.mouse.left" => Some(0),
        "key.mouse.right" => Some(1),
        "key.mouse.middle" => Some(2),
        other => other
            .strip_prefix("key.mouse.")
            .and_then(|s| s.parse::<i32>().ok())
            .map(|n| (n - 1).max(0)),
    }
}

/// Resolve the GLFW mouse button bound to one of our mod's dedicated keybinds (`KEY_FIRE` / `KEY_ADS`),
/// completely independent of Minecraft's vanilla `key.attack` / `key.use` bindings!
fn bound_mod_mouse_button(host: &dyn ClientHost, id: &str, fallback: i32) -> Option<i32> {
    match host.mod_key(MOD_ID, id) {
        Some((key, _)) => parse_mouse_button(&key),
        None => Some(fallback),
    }
}

/// Resolve the GLFW mouse button currently bound to a vanilla action (`"key.attack"` or `"key.use"`).
fn bound_vanilla_mouse_button(host: &dyn ClientHost, action_id: &str) -> Option<i32> {
    for kb in host.all_keybinds() {
        if kb.owner.is_empty() && kb.id == action_id {
            return parse_mouse_button(&kb.key);
        }
    }
    None
}

struct LoadedState {
    local_registry: Arc<GunpackRegistry>,
    active_registry: RwLock<Arc<GunpackRegistry>>,
    local_bundle: ConfigBundle,
    active_bundle: RwLock<ConfigBundle>,
    cfg_dir: PathBuf,
    session_synced: AtomicBool,
    report: LoadReport,
    elapsed_ms: f64,
    dir: PathBuf,
}

static STATE: OnceLock<LoadedState> = OnceLock::new();
static VIEWMODEL: OnceLock<Mutex<ClientViewmodelState>> = OnceLock::new();
static LAST_CAM_POS: OnceLock<Mutex<Option<[f64; 3]>>> = OnceLock::new();
/// Latest exact animated view-space laser ray `(p0_view, dir_view)` from `hand_drawn.rs`,
/// transformed with the current frame's camera in `render_hand` at full monitor FPS (zero lag!).
static VIEWMODEL_LASER_VIEW_RAY: OnceLock<Mutex<Option<([f32; 3], [f32; 3])>>> = OnceLock::new();
static SHOOT_CHANNEL: OnceLock<ToServer<Vec<u8>>> = OnceLock::new();
static SOUND_CHANNEL: OnceLock<ToServer<Vec<u8>>> = OnceLock::new();
static GUN_SYNC_CHANNEL: OnceLock<ToServer<Vec<u8>>> = OnceLock::new();
static HIT_FEEDBACK_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static OPEN_WORKBENCH_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static FLASHBANG_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static DECOY_SOUND_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static WORLD_FX_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static CONFIG_HASH_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static CONFIG_REQ_CHANNEL: OnceLock<ToServer<Vec<u8>>> = OnceLock::new();
static CONFIG_SYNC_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static KILL_FEED_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static VIGNETTE_CHANNEL: OnceLock<ToClient<Vec<u8>>> = OnceLock::new();
static CONFIG_REQ_PENDING: AtomicBool = AtomicBool::new(false);
static FLASHBANG_STATE: OnceLock<Mutex<(f32, Instant)>> = OnceLock::new();
static HELD_GRENADE: OnceLock<Mutex<Option<(u8, f32, bool)>>> = OnceLock::new();
static GRENADE_THROW_ANIM: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
static GRENADE_ITEM_KEYS: OnceLock<[ItemKey; 5]> = OnceLock::new();
static VEST_ITEM_KEY: OnceLock<ItemKey> = OnceLock::new();
static PLATE_ITEM_KEY: OnceLock<ItemKey> = OnceLock::new();
static NVG_ITEM_KEY: OnceLock<ItemKey> = OnceLock::new();
static SHOTGUN_SHELL_ITEM_KEY: OnceLock<ItemKey> = OnceLock::new();
static RPG_ROCKET_ITEM_KEY: OnceLock<ItemKey> = OnceLock::new();
static DESTRUCTIBLE_ENTITY_KEYS: OnceLock<Vec<EntityTypeKey>> = OnceLock::new();
static CLIENT_PLATE_HP: OnceLock<Mutex<Option<(u16, u16)>>> = OnceLock::new();
static SMOKE_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static CAMPFIRE_SMOKE_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static CLOUD_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static FLAME_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static CRIT_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static BLOCK_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static END_ROD_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static DRAGON_BREATH_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static WITCH_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();
static BLINDNESS_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static SLOWNESS_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static POISON_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static WEAKNESS_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static WITHER_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static GLOWING_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static LEVITATION_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static INSTANT_DAMAGE_EFFECT: OnceLock<EffectKey> = OnceLock::new();
static INSTANT_HEALTH_EFFECT: OnceLock<EffectKey> = OnceLock::new();

fn ballistic_fx_keys() -> BallisticFxKeys {
    BallisticFxKeys {
        smoke: SMOKE_PARTICLE.get().copied(),
        campfire_smoke: CAMPFIRE_SMOKE_PARTICLE.get().copied(),
        flame: FLAME_PARTICLE.get().copied(),
        crit: CRIT_PARTICLE.get().copied(),
        block: BLOCK_PARTICLE.get().copied(),
        end_rod: END_ROD_PARTICLE.get().copied(),
        dragon_breath: DRAGON_BREATH_PARTICLE.get().copied(),
        witch: WITCH_PARTICLE.get().copied(),
        poison: POISON_EFFECT.get().copied(),
        slowness: SLOWNESS_EFFECT.get().copied(),
        weakness: WEAKNESS_EFFECT.get().copied(),
        wither: WITHER_EFFECT.get().copied(),
        glowing: GLOWING_EFFECT.get().copied(),
        levitation: LEVITATION_EFFECT.get().copied(),
        instant_damage: INSTANT_DAMAGE_EFFECT.get().copied(),
        instant_health: INSTANT_HEALTH_EFFECT.get().copied(),
        vest_key: VEST_ITEM_KEY.get().copied(),
        destructible_entities: DESTRUCTIBLE_ENTITY_KEYS
            .get()
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        settings: registry().settings.clone(),
        kill_feed_chan: KILL_FEED_CHANNEL.get(),
        vignette_chan: VIGNETTE_CHANNEL.get(),
    }
}

fn state() -> &'static LoadedState {
    STATE.get_or_init(|| {
        let dir = PathBuf::from(GUNPACKS_DIR);
        let _ = std::fs::create_dir_all(&dir);
        let cfg_dir = dir
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("config")
            .join("strikeforce");
        let start = Instant::now();
        let (registry, report) = GunpackRegistry::load_directory(&dir);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let local_bundle = ConfigBundle::load_from_dir(&cfg_dir);
        let local_registry = Arc::new(registry);
        LoadedState {
            active_registry: RwLock::new(Arc::clone(&local_registry)),
            local_registry,
            active_bundle: RwLock::new(local_bundle.clone()),
            local_bundle,
            cfg_dir,
            session_synced: AtomicBool::new(false),
            report,
            elapsed_ms,
            dir,
        }
    })
}

fn viewmodel() -> &'static Mutex<ClientViewmodelState> {
    VIEWMODEL.get_or_init(|| Mutex::new(ClientViewmodelState::default()))
}

/// Compute the current CS:GO flashbang pure snow-white overlay alpha (shared by both HUD and all open menus
/// so opening Inventory / ESC / Chat can never bypass a flashbang!).
fn current_flashbang_alpha() -> f32 {
    let mut st = FLASHBANG_STATE
        .get_or_init(|| Mutex::new((0.0, Instant::now())))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if st.0 <= 0.005 {
        return 0.0;
    }
    let elapsed = st.1.elapsed().as_secs_f32();
    let intensity = st.0;
    let peak = if intensity >= 0.55 {
        1.0
    } else {
        (intensity / 0.55).clamp(0.45, 1.0)
    };
    let hold = 1.75 * intensity;
    let fade = 0.85;
    let a = if elapsed < hold {
        peak
    } else {
        let t = ((elapsed - hold) / fade).clamp(0.0, 1.0);
        peak * (1.0 - t).powf(2.4)
    };
    if a <= 0.005 {
        st.0 = 0.0;
        0.0
    } else {
        a
    }
}

/// Access the active `GunpackRegistry` (local baseline, or session-synced server override when connected).
pub fn registry() -> Arc<GunpackRegistry> {
    let st = state();
    Arc::clone(&st.active_registry.read().unwrap_or_else(|e| e.into_inner()))
}

/// Persist updated `ModSettings` on the server (`settings.json`), hot-swap the active registry,
/// and return the zlib-compressed `ConfigBundle` ready to broadcast to all connected clients.
pub fn apply_server_settings_and_save(settings: ModSettings) -> Option<Vec<u8>> {
    let st = state();
    let json_text = pack::config::serialize_settings(&settings);
    let _ = std::fs::create_dir_all(&st.cfg_dir);
    let _ = std::fs::write(st.cfg_dir.join("settings.json"), json_text.as_bytes());
    {
        let mut reg_w = st.active_registry.write().unwrap_or_else(|e| e.into_inner());
        let next = Arc::new(reg_w.with_settings(settings));
        *reg_w = next;
    }
    let mut bundle = ConfigBundle::load_from_dir(&st.cfg_dir);
    if bundle.settings_json.is_empty() {
        bundle.settings_json = json_text.into_bytes();
    }
    let compressed = bundle.encode_compressed();
    *st.active_bundle.write().unwrap_or_else(|e| e.into_inner()) = bundle;
    compressed
}

/// Reload `settings.json`, `attachments.json`, and `weapons.json` from the server's config directory,
/// hot-swap the active registry, and return the zlib-compressed `ConfigBundle` for client sync.
pub fn reload_server_config_from_disk() -> Option<Vec<u8>> {
    let st = state();
    let bundle = ConfigBundle::load_from_dir(&st.cfg_dir);
    let next = Arc::new(st.local_registry.with_config_bundle(&bundle));
    *st.active_registry.write().unwrap_or_else(|e| e.into_inner()) = next;
    let compressed = bundle.encode_compressed();
    *st.active_bundle.write().unwrap_or_else(|e| e.into_inner()) = bundle;
    compressed
}

/// Apply a server-pushed compressed `ConfigBundle` strictly in-memory for the current session
/// (never overwrites the client's local config files on disk!).
fn apply_client_config_sync(bytes: &[u8]) {
    let Some(bundle) = ConfigBundle::decode_compressed(bytes) else {
        return;
    };
    let st = state();
    let next = Arc::new(st.local_registry.with_config_bundle(&bundle));
    *st.active_registry.write().unwrap_or_else(|e| e.into_inner()) = next;
    *st.active_bundle.write().unwrap_or_else(|e| e.into_inner()) = bundle;
    st.session_synced.store(true, Ordering::Relaxed);
}

/// Restore the client's local config baseline when disconnecting from a server.
fn restore_local_config_if_synced() {
    let Some(st) = STATE.get() else {
        return;
    };
    if st.session_synced.swap(false, Ordering::Relaxed) {
        *st.active_registry.write().unwrap_or_else(|e| e.into_inner()) =
            Arc::clone(&st.local_registry);
        *st.active_bundle.write().unwrap_or_else(|e| e.into_inner()) = st.local_bundle.clone();
    }
}

/// Update the latest exact animated view-space laser ray from `hand_drawn.rs`.
pub fn set_viewmodel_laser_view_ray(ray: Option<([f32; 3], [f32; 3])>) {
    *VIEWMODEL_LASER_VIEW_RAY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = ray;
}

/// Raycast the live laser beam in world space using the exact current camera pose `(cam_pos, yaw, pitch)`
/// and latest view-space laser diode ray (returns `(hit_dist, hit_world_opt)`).
fn raycast_laser_for_frame(
    host: &dyn ClientHost,
    cam_pos: [f64; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    max_dist: f32,
) -> (f32, Option<[f64; 3]>) {
    let Some(player) = host.local_player() else {
        return (max_dist, None);
    };
    let Some(level) = player.entity().level(host) else {
        return (max_dist, None);
    };
    let view_ray = *VIEWMODEL_LASER_VIEW_RAY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (origin, dir) = match view_ray {
        Some((p0_arr, dir_arr)) => {
            let (cam_right, cam_up, cam_fwd) = crate::math::camera_basis(yaw_deg, pitch_deg);
            let cam_eye = glam::DVec3::new(cam_pos[0], cam_pos[1], cam_pos[2]);
            let o = crate::math::view_to_world(
                glam::Vec3::from_array(p0_arr),
                cam_right,
                cam_up,
                cam_fwd,
                cam_eye,
            );
            let d = (cam_right * dir_arr[0] + cam_up * dir_arr[1] - cam_fwd * dir_arr[2])
                .normalize_or_zero();
            ([o.x, o.y, o.z], [d.x as f64, d.y as f64, d.z as f64])
        }
        None => {
            let fwd = crate::math::camera_look_dir(yaw_deg, pitch_deg);
            (cam_pos, [fwd.x, fwd.y, fwd.z])
        }
    };
    let range = max_dist as f64;
    let end = [
        origin[0] + dir[0] * range,
        origin[1] + dir[1] * range,
        origin[2] + dir[2] * range,
    ];
    if let Some(hit) = level.clip(host, origin, end, ClipBlock::Collider, ClipFluid::None)
        && !hit.miss
    {
        let dx = hit.location[0] - origin[0];
        let dy = hit.location[1] - origin[1];
        let dz = hit.location[2] - origin[2];
        let dist = ((dx * dx + dy * dy + dz * dz).sqrt() as f32).clamp(0.15, max_dist);
        (dist, Some(hit.location))
    } else {
        (max_dist, None)
    }
}

/// Snapshot active world-space laser FX `(scoped_beam, contact_star_world, rgb)` for `world_drawn.rs`
/// (renders the scoped IR/visible beam AND the crisp 3×3 pixel `+` star at surface contact!).
pub fn snapshot_laser_world_fx() -> Option<(Option<([f64; 3], [f64; 3])>, Option<[f64; 3]>, [f32; 3])> {
    let reg = registry();
    let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
    vm.snapshot_laser_world_fx(&reg)
}

/// Called per frame from `src/mixins/hand_drawn.rs` to advance animations & ADS smoothly
/// at native monitor refresh rate.
pub fn step_and_snapshot_viewmodel(
    reg: &GunpackRegistry,
    dt_secs: f32,
) -> Option<ViewmodelSnapshot> {
    let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
    vm.step_and_snapshot(reg, dt_secs)
}

/// Fast check used by the `render_needs` mixin to request the world depth buffer when casings, grenades, smoke clouds, or laser FX exist.
pub fn has_world_objects() -> bool {
    let reg = registry();
    let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
    !vm.casings.is_empty()
        || gameplay::gear::has_active_grenades()
        || gameplay::gear::has_active_smoke_clouds()
        || vm.snapshot_laser_world_fx(&reg).is_some()
}

/// Snapshot active CS:GO smoke clouds `(world_pos, age_secs, max_secs)` for custom large 3D smoke puffs in `world_drawn.rs`.
pub fn snapshot_smoke_clouds() -> Vec<([f64; 3], f32, f32)> {
    gameplay::gear::snapshot_smoke_clouds()
}

/// Snapshot active 3D thrown grenades `(world_pos, euler_rot, kind_u8)` for `world_drawn.rs`.
pub fn snapshot_world_grenades() -> Vec<([f64; 3], [f32; 3], u8)> {
    gameplay::gear::snapshot_world_grenades()
}

/// Trigger the first-person throwable swing animation (like throwing a snowball).
fn trigger_grenade_throw_anim() {
    let min_gap = (registry().settings.throw_cooldown_ticks as f32 / 20.0).max(0.20);
    let mut anim = GRENADE_THROW_ANIM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let ready = anim
        .map(|t| t.elapsed().as_secs_f32() >= min_gap * 0.85)
        .unwrap_or(true);
    if ready {
        *anim = Some(Instant::now());
    }
}

/// Snapshot currently held 3D throwable grenade `(kind_u8, light_level, tactical_gloves, throw_t)` for `hand_drawn.rs`.
/// `throw_t` advances from `0.0..1.0` over 0.36s during a throw swing (`0.0` at rest).
pub fn snapshot_held_grenade() -> Option<(u8, f32, bool, f32)> {
    let (kind, light, gloves) = (*HELD_GRENADE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()))?;
    let mut anim = GRENADE_THROW_ANIM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let throw_t = if let Some(t0) = *anim {
        let p = t0.elapsed().as_secs_f32() / 0.36;
        if p >= 1.0 {
            *anim = None;
            0.0
        } else {
            p
        }
    } else {
        0.0
    };
    Some((kind, light, gloves, throw_t))
}

/// Load a 3D throwable grenade model (`baseball_grenade.json` or `stun_grenade.json`) from the loaded gunpack.
pub fn load_grenade_model(kind: u8) -> Option<(u16, std::sync::Arc<pack::model::ModelGeometry>)> {
    let reg = registry();
    // Frag (0) & Molotov (4) use the rounded baseball grenade / bottle silhouette; Stun (1), Smoke (2), Decoy (3) use the canister!
    let entry = if matches!(kind, 1 | 2 | 3) {
        "assets/tac/models/item/stun_grenade.json"
    } else {
        "assets/tac/models/item/baseball_grenade.json"
    };
    for pack_idx in 0..reg.packs.len() {
        if let Some(geo) = reg.load_standalone_model(pack_idx as u16, entry) {
            return Some((pack_idx as u16, geo));
        }
    }
    None
}

/// Snapshot world-space ejected brass casings & shotgun shells for the `world_drawn` mixin
/// (rendered with the real hardware world depth buffer so grass, blocks, and walls occlude them).
pub fn snapshot_world_casings() -> (f32, Vec<([f64; 3], [f32; 3], bool)>) {
    let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
    let list = vm
        .casings
        .iter()
        .map(|c| {
            (
                [c.world_pos.x, c.world_pos.y, c.world_pos.z],
                [c.rot.x, c.rot.y, c.rot.z],
                c.is_shotgun,
            )
        })
        .collect();
    (vm.light_level, list)
}

#[derive(Default)]
struct GunItemPart;

#[mod_api::horizon_part]
impl ItemPart for GunItemPart {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let reg = registry();
        if let Some(gun_key) = gun_key_from_stack(event.stack)
            && let Some(id) = reg.find_gun_id(&gun_key)
        {
            render::icon::draw_gun_slot_icon(
                &mut *event.draw,
                &reg,
                id,
                event.x as f32,
                event.y as f32,
            );
        }
    }

    fn should_cause_reequip_animation(
        &self,
        _host: &dyn ClientHost,
        event: &mut ShouldCauseReequipAnimationEvent<'_>,
    ) {
        // Prevent hand-dip when `fired` counter updates in place; allow swap animation on slot change.
        event.reequip = event.slot_changed;
    }
}

#[derive(Default)]
struct AmmoItemPart;

#[mod_api::horizon_part]
impl ItemPart for AmmoItemPart {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let item = event.stack.item();
        let is_rocket = RPG_ROCKET_ITEM_KEY.get().copied() == Some(item);
        let is_shell = SHOTGUN_SHELL_ITEM_KEY.get().copied() == Some(item);
        if let Some(ammo_key) = ammo_key_from_stack(event.stack) {
            if !is_rocket && !is_shell {
                let reg = registry();
                render::icon::draw_ammo_slot_icon(
                    &mut *event.draw,
                    &reg,
                    &ammo_key,
                    event.stack.count(),
                    event.x as f32,
                    event.y as f32,
                );
            }
            // Show a crisp 4x4 colored corner badge for special round types (Blaze, Dragon's Breath, AP, Tracer, Tipped, etc.).
            if !is_rocket {
                let bt = ammo_type_from_stack(event.stack, &ammo_key);
                if bt != BulletType::default_for_caliber(&ammo_key) {
                    let bx = event.x as f32 + 1.0;
                    let by = event.y as f32 + 1.0;
                    event.draw.fill([bx - 0.5, by - 0.5, 5.0, 5.0], 0xDD0B_0E12);
                    event.draw.fill([bx, by, 4.0, 4.0], bt.color_argb());
                    if bt == BulletType::DragonsBreath {
                        event.draw.fill([bx + 1.0, by + 1.0, 2.0, 2.0], 0xFFF5_EEFF);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct MagazineItemPart;

#[mod_api::horizon_part]
impl ItemPart for MagazineItemPart {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        if let Some(mag) = mag_state_from_stack(event.stack) {
            render::icon::draw_mag_slot_icon(
                &mut *event.draw,
                &mag.mag_style,
                &mag.ammo_key,
                event.x as f32,
                event.y as f32,
            );
        }
    }

    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        if repack_held_magazine(host, player, event.stack) {
            if let Some(level) = player.entity().level(host)
                && let Some(pos) = player.entity().eye_position(host)
            {
                level.play_sound(
                    host,
                    "minecraft:block.iron_trapdoor.close",
                    pos,
                    SoundSource::Players,
                    0.65,
                    1.45,
                );
            }
            Some(InteractionResult::Success)
        } else {
            None
        }
    }
}

struct GrenadeItemPart(gameplay::gear::GrenadeKind);

#[mod_api::horizon_part]
impl ItemPart for GrenadeItemPart {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            HostSide::Client(_) => {
                trigger_grenade_throw_anim();
                None
            }
            HostSide::Server(host) => {
                let player = host.player(event.player)?;
                if gameplay::gear::throw_grenade(
                    host,
                    player,
                    event.hand,
                    event.stack.item(),
                    self.0,
                    &registry().settings,
                ) {
                    Some(InteractionResult::Success)
                } else {
                    None
                }
            }
        }
    }
}

#[derive(Default)]
struct AmmoBoxBlockPart;

#[mod_api::horizon_part]
impl BlockPart for AmmoBoxBlockPart {
    fn use_item_on(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let reg = registry();
        if gameplay::gear::use_ammo_box(host, &reg, player) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }

    fn use_without_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let reg = registry();
        if gameplay::gear::use_ammo_box(host, &reg, player) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct WorkbenchBlockPart;

#[mod_api::horizon_part]
impl BlockPart for WorkbenchBlockPart {
    fn use_item_on(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let reg = registry();
        if gameplay::gear::use_gun_workbench(
            host,
            &reg,
            player,
            OPEN_WORKBENCH_CHANNEL.get(),
        ) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }

    fn use_without_item(
        &self,
        host: &mut dyn ServerHost,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let player = host.player(event.click.player)?;
        let reg = registry();
        if gameplay::gear::use_gun_workbench(
            host,
            &reg,
            player,
            OPEN_WORKBENCH_CHANNEL.get(),
        ) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct ArmorPlatePart;

#[mod_api::horizon_part]
impl ItemPart for ArmorPlatePart {
    fn use_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let vest_key = VEST_ITEM_KEY.get().copied()?;
        let reg = registry();
        if gameplay::armor::insert_armor_plate(
            host,
            player,
            event.hand,
            event.stack.item(),
            vest_key,
            &reg.settings,
        ) {
            Some(InteractionResult::Success)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct StrikeForceMod;

#[mod_api::horizon_mod]
impl Hooks for StrikeForceMod {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let keys = [
            (KEY_FIRE, "key.mouse.left", "key.strikeforce.fire"),
            (KEY_ADS, "key.mouse.right", "key.strikeforce.ads"),
            (KEY_RELOAD, "key.keyboard.r", "key.strikeforce.reload"),
            (KEY_UNLOAD, "key.keyboard.u", "key.strikeforce.unload"),
            (KEY_MAG_CHECK, "key.keyboard.c", "key.strikeforce.mag_check"),
            (KEY_CLEAR_JAM, "key.keyboard.j", "key.strikeforce.clear_jam"),
            (KEY_FIRE_MODE, "key.keyboard.x", "key.strikeforce.fire_mode"),
            (KEY_ATTACHMENTS, "key.keyboard.z", "key.strikeforce.attachments"),
            (KEY_CANT_LEFT, "key.keyboard.left.bracket", "key.strikeforce.cant_left"),
            (KEY_CANT_RIGHT, "key.keyboard.right.bracket", "key.strikeforce.cant_right"),
            (KEY_NVG, "key.keyboard.n", "key.strikeforce.nvg"),
            (KEY_LASER_TOGGLE, "key.keyboard.l", "key.strikeforce.laser_toggle"),
        ];
        for (id, default_key, label) in keys {
            r.register_key_mapping(
                KeyRegistration::new(id, default_key)
                    .label(label)
                    .context(KeyConflictContext::InGame),
            );
        }
        let _ = r.register_setting(
            SettingSpec::toggle(
                SETTING_TACTICAL_GLOVES,
                "strikeforce.setting.tactical_gloves",
                true,
            )
            .tooltip("strikeforce.setting.tactical_gloves.tooltip"),
        );

        let gun_item = r.item_key("strikeforce:gun");
        r.item_part(gun_item, GunItemPart);
        let ammo_item = r.item_key("strikeforce:ammo");
        r.item_part(ammo_item, AmmoItemPart);
        let shell_item = r.item_key("strikeforce:shotgun_shell");
        let _ = SHOTGUN_SHELL_ITEM_KEY.set(shell_item);
        r.item_part(shell_item, AmmoItemPart);
        let rocket_item = r.item_key("strikeforce:rpg_rocket");
        let _ = RPG_ROCKET_ITEM_KEY.set(rocket_item);
        r.item_part(rocket_item, AmmoItemPart);
        let mag_item = r.item_key("strikeforce:magazine");
        r.item_part(mag_item, MagazineItemPart);
        let grenade_keys = gameplay::gear::GrenadeKind::ALL.map(|kind| {
            let key = r.item_key(kind.item_id());
            r.item_part(key, GrenadeItemPart(kind));
            key
        });
        let _ = GRENADE_ITEM_KEYS.set(grenade_keys);
        let vest_item = r.item_key("strikeforce:bulletproof_vest");
        let _ = VEST_ITEM_KEY.set(vest_item);
        let plate_item = r.item_key("strikeforce:armor_plate");
        let _ = PLATE_ITEM_KEY.set(plate_item);
        r.item_part(plate_item, ArmorPlatePart);
        let nvg_item = r.item_key("strikeforce:nvg_goggles");
        let _ = NVG_ITEM_KEY.set(nvg_item);

        let ammo_box_blk = r.block_key("strikeforce:ammo_box");
        r.block_part(ammo_box_blk, AmmoBoxBlockPart);
        let workbench_blk = r.block_key("strikeforce:gun_workbench");
        r.block_part(workbench_blk, WorkbenchBlockPart);

        let _ = SMOKE_PARTICLE.set(r.particle_key("minecraft:smoke"));
        let _ = CAMPFIRE_SMOKE_PARTICLE.set(r.particle_key("minecraft:campfire_signal_smoke"));
        let _ = CLOUD_PARTICLE.set(r.particle_key("minecraft:cloud"));
        let _ = FLAME_PARTICLE.set(r.particle_key("minecraft:flame"));
        let _ = CRIT_PARTICLE.set(r.particle_key("minecraft:crit"));
        let _ = BLOCK_PARTICLE.set(r.particle_key("minecraft:block"));
        let _ = END_ROD_PARTICLE.set(r.particle_key("minecraft:end_rod"));
        let _ = DRAGON_BREATH_PARTICLE.set(r.particle_key("minecraft:dragon_breath"));
        let _ = WITCH_PARTICLE.set(r.particle_key("minecraft:witch"));
        let _ = BLINDNESS_EFFECT.set(r.effect_key("minecraft:blindness"));
        let _ = SLOWNESS_EFFECT.set(r.effect_key("minecraft:slowness"));
        let _ = POISON_EFFECT.set(r.effect_key("minecraft:poison"));
        let _ = WEAKNESS_EFFECT.set(r.effect_key("minecraft:weakness"));
        let _ = WITHER_EFFECT.set(r.effect_key("minecraft:wither"));
        let _ = GLOWING_EFFECT.set(r.effect_key("minecraft:glowing"));
        let _ = LEVITATION_EFFECT.set(r.effect_key("minecraft:levitation"));
        let _ = INSTANT_DAMAGE_EFFECT.set(r.effect_key("minecraft:instant_damage"));
        let _ = INSTANT_HEALTH_EFFECT.set(r.effect_key("minecraft:instant_health"));

        // Allowlist of non-living destructible entities that bullets & blasts can damage/break
        // (minecarts, boats, rafts, end crystals, paintings, item frames — never XP orbs or dropped items!).
        let destructible_ids = [
            "minecraft:minecart",
            "minecraft:chest_minecart",
            "minecraft:furnace_minecart",
            "minecraft:hopper_minecart",
            "minecraft:tnt_minecart",
            "minecraft:spawner_minecart",
            "minecraft:command_block_minecart",
            "minecraft:end_crystal",
            "minecraft:painting",
            "minecraft:item_frame",
            "minecraft:glow_item_frame",
            "minecraft:oak_boat",
            "minecraft:spruce_boat",
            "minecraft:birch_boat",
            "minecraft:jungle_boat",
            "minecraft:acacia_boat",
            "minecraft:dark_oak_boat",
            "minecraft:mangrove_boat",
            "minecraft:cherry_boat",
            "minecraft:pale_oak_boat",
            "minecraft:bamboo_raft",
            "minecraft:oak_chest_boat",
            "minecraft:spruce_chest_boat",
            "minecraft:birch_chest_boat",
            "minecraft:jungle_chest_boat",
            "minecraft:acacia_chest_boat",
            "minecraft:dark_oak_chest_boat",
            "minecraft:mangrove_chest_boat",
            "minecraft:cherry_chest_boat",
            "minecraft:pale_oak_chest_boat",
            "minecraft:bamboo_chest_raft",
        ];
        let _ = DESTRUCTIBLE_ENTITY_KEYS.set(
            destructible_ids
                .iter()
                .map(|id| r.entity_type_key(id))
                .collect(),
        );

        // Register serverbound payloads for authoritative shooting & mechanical sound cues.
        let mut pay_handlers = r.payload_handlers();
        let mut reg_pay = pay_handlers.registrar("1");
        let shoot_tok = reg_pay.play_to_server_typed::<Vec<u8>>(
            PayloadId("strikeforce:shoot".into()),
            |bytes, ctx| {
                let Some(pkt) = ShootPacket::decode(&bytes) else {
                    return Ok(());
                };
                let Ok(player) = ctx.player() else {
                    return Ok(());
                };
                let Ok(host) = ctx.server_host() else {
                    return Ok(());
                };
                let reg = registry();
                handle_server_shot(
                    host,
                    &reg,
                    player,
                    pkt,
                    ballistic_fx_keys(),
                    HIT_FEEDBACK_CHANNEL.get(),
                );
                Ok(())
            },
        );
        let hit_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:hit_fb".into()),
            |bytes, _ctx| {
                if let Some(&b) = bytes.first() {
                    let fb = HitFeedback::from_byte(b);
                    if fb != HitFeedback::None {
                        let hs = fb == HitFeedback::Headshot;
                        audio::play_hit_feedback(hs);
                        let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
                        vm.trigger_hitmarker(hs);
                    }
                }
                Ok(())
            },
        );
        let sound_tok = reg_pay.play_to_server_typed::<Vec<u8>>(
            PayloadId("strikeforce:sound".into()),
            |bytes, ctx| {
                let Some(&b) = bytes.first() else {
                    return Ok(());
                };
                let Some(cue) = SoundCueKind::from_byte(b) else {
                    return Ok(());
                };
                let Ok(player) = ctx.player() else {
                    return Ok(());
                };
                let Ok(host) = ctx.server_host() else {
                    return Ok(());
                };
                handle_server_sound_cue(host, player, cue);
                Ok(())
            },
        );
        let sync_tok = reg_pay.play_to_server_typed::<Vec<u8>>(
            PayloadId("strikeforce:gun_sync".into()),
            |bytes, ctx| {
                let Some(pkt) = GunSyncPacket::decode(&bytes) else {
                    return Ok(());
                };
                let Ok(player) = ctx.player() else {
                    return Ok(());
                };
                let Ok(host) = ctx.server_host() else {
                    return Ok(());
                };
                let reg = registry();
                handle_server_gun_sync(host, &reg, player, pkt);
                Ok(())
            },
        );
        let wb_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:open_wb".into()),
            |_bytes, _ctx| {
                let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
                if vm.active {
                    vm.tactical.jam = gameplay::JamKind::None;
                    vm.tactical.fouling = 0.0;
                    vm.attachment_menu_open = true;
                }
                Ok(())
            },
        );
        let flash_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:flash".into()),
            |bytes, _ctx| {
                if let Some(&b) = bytes.first() {
                    let intensity = (b as f32 / 255.0).clamp(0.15, 1.0);
                    audio::play_flashbang_tinnitus(intensity);
                    let cur_alpha = current_flashbang_alpha();
                    let mut st = FLASHBANG_STATE
                        .get_or_init(|| Mutex::new((0.0, Instant::now())))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    // Never let a weak flash restart a nearly-expired 1.0 flash at full 100% blindness!
                    if intensity >= cur_alpha {
                        st.0 = intensity;
                        st.1 = Instant::now();
                    }
                }
                Ok(())
            },
        );
        let decoy_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:decoy_snd".into()),
            |bytes, _ctx| {
                if bytes.len() >= 14 {
                    let x = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64;
                    let y = f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as f64;
                    let z = f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as f64;
                    let seq = u16::from_le_bytes([bytes[12], bytes[13]]);
                    let cam_pos = LAST_CAM_POS
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .unwrap_or([x, y, z]);
                    let d = ((x - cam_pos[0]).powi(2)
                        + (y - cam_pos[1]).powi(2)
                        + (z - cam_pos[2]).powi(2))
                    .sqrt() as f32;
                    let vol = (1.0 - d / 48.0).clamp(0.08, 1.0) * 0.92;
                    let pitch = 0.97 + ((seq % 5) as f32) * 0.015;
                    let reg = registry();
                    // Play the configured decoy gunshot sound from `settings.json`, falling back to any gun with a fire sound.
                    let decoy_gun = reg
                        .guns
                        .iter()
                        .find(|g| g.key == reg.settings.decoy_sound_gun && g.sounds.fire.is_some())
                        .or_else(|| reg.guns.iter().find(|g| g.sounds.fire.is_some()));
                    if let Some(gun) = decoy_gun
                        && let Some(snd) = gun.sounds.fire.as_deref()
                    {
                        let _ = audio::play_pack_sound(&reg, gun.pack_index, snd, vol, pitch);
                    }
                }
                Ok(())
            },
        );
        let world_fx_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:world_fx".into()),
            |bytes, _ctx| {
                gameplay::gear::apply_world_fx_packet(&bytes);
                Ok(())
            },
        );
        let cfg_hash_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:config_hash".into()),
            |bytes, _ctx| {
                if bytes.len() >= 8 {
                    let server_hash = u64::from_le_bytes(bytes[0..8].try_into().unwrap_or([0; 8]));
                    let local_hash = state()
                        .active_bundle
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .hash64();
                    if server_hash != local_hash {
                        CONFIG_REQ_PENDING.store(true, Ordering::Relaxed);
                    }
                }
                Ok(())
            },
        );
        let cfg_req_tok = reg_pay.play_to_server_typed::<Vec<u8>>(
            PayloadId("strikeforce:config_req".into()),
            |_bytes, ctx| {
                let Ok(player) = ctx.player() else {
                    return Ok(());
                };
                let Ok(host) = ctx.server_host() else {
                    return Ok(());
                };
                if let Some(chan) = CONFIG_SYNC_CHANNEL.get()
                    && let Some(payload) = state()
                        .active_bundle
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .encode_compressed()
                {
                    let _ = chan.send(host, player, &payload);
                }
                Ok(())
            },
        );
        let cfg_sync_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:config_sync".into()),
            |bytes, _ctx| {
                apply_client_config_sync(&bytes);
                Ok(())
            },
        );
        let kill_feed_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:kill_feed".into()),
            |bytes, _ctx| {
                let max_entries = registry().settings.kill_feed_max_entries.clamp(1, 12) as usize;
                gameplay::kill_feed::push_client_kill_feed(&bytes, max_entries);
                Ok(())
            },
        );
        let vignette_tok = reg_pay.play_to_client_typed::<Vec<u8>>(
            PayloadId("strikeforce:vignette".into()),
            |bytes, _ctx| {
                if bytes.len() >= 2 {
                    gameplay::kill_feed::trigger_client_vignette(bytes[0], bytes[1] as f32 / 255.0);
                }
                Ok(())
            },
        );
        let _ = SHOOT_CHANNEL.set(shoot_tok);
        let _ = SOUND_CHANNEL.set(sound_tok);
        let _ = GUN_SYNC_CHANNEL.set(sync_tok);
        let _ = HIT_FEEDBACK_CHANNEL.set(hit_tok);
        let _ = OPEN_WORKBENCH_CHANNEL.set(wb_tok);
        let _ = FLASHBANG_CHANNEL.set(flash_tok);
        let _ = DECOY_SOUND_CHANNEL.set(decoy_tok);
        let _ = WORLD_FX_CHANNEL.set(world_fx_tok);
        let _ = CONFIG_HASH_CHANNEL.set(cfg_hash_tok);
        let _ = CONFIG_REQ_CHANNEL.set(cfg_req_tok);
        let _ = CONFIG_SYNC_CHANNEL.set(cfg_sync_tok);
        let _ = KILL_FEED_CHANNEL.set(kill_feed_tok);
        let _ = VIGNETTE_CHANNEL.set(vignette_tok);
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        gameplay::commands::register_strikeforce_commands(event.commands);
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut RunModCommandEvent<'_>,
    ) -> Flow {
        gameplay::commands::run_strikeforce_command(host, event, CONFIG_SYNC_CHANNEL.get())
    }

    fn item_stacked_on_other(
        &self,
        _ctx: &dyn LoopContext,
        event: &mut ItemStackedOnOtherEvent<'_, '_>,
    ) -> Flow {
        let Some(carried) = event.event.carried.get().cloned() else {
            return Flow::Continue;
        };
        let Some(clicked_item) = event.event.clicked.item() else {
            return Flow::Continue;
        };
        if !event.event.clicked.allow_modification() {
            return Flow::Continue;
        }
        // Left-click packs as many matching rounds as fit; right-click loads 1 round (Bundle-style!).
        let single_round = !event.event.primary;

        // Direction 1: Carried Magazine clicked onto Loose Ammo slot.
        if let Some((updated_mag, take)) = bundle_pack_into_mag(&carried, &clicked_item, single_round) {
            if event.event.clicked.safe_take(take, take).is_some() {
                event.event.carried.set(Some(updated_mag));
                event.event.cancellation_result = true;
                return Flow::Cancel;
            }
        }

        // Direction 2: Carried Loose Ammo clicked onto Magazine slot.
        if let Some((updated_mag, take)) = bundle_pack_into_mag(&clicked_item, &carried, single_round) {
            if event.event.clicked.may_place(&updated_mag)
                && event.event.clicked.safe_take(1, 1).is_some()
            {
                let _ = event.event.clicked.safe_insert(Some(updated_mag), 1);
                let left = carried.count().saturating_sub(take);
                if left == 0 {
                    event.event.carried.set(None);
                } else {
                    let mut rem = carried;
                    let _ = rem.set_count(left);
                    event.event.carried.set(Some(rem));
                }
                event.event.cancellation_result = true;
                return Flow::Cancel;
            }
        }

        Flow::Continue
    }

    fn server_tick(&self, host: &mut dyn ServerHost, _: &mut ServerTickEvent) {
        static STACK_CHECK_TICK: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let tick = STACK_CHECK_TICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let reg = registry();
        if tick % 20 == 0
            && let Some(gkeys) = GRENADE_ITEM_KEYS.get()
        {
            let players = host.players().server_players();
            let settings = &reg.settings;
            for p in players {
                gameplay::items::enforce_inventory_stack_limits(host, p, settings, gkeys);
            }
        }
        gameplay::ballistics::tick_bullets(host, ballistic_fx_keys(), HIT_FEEDBACK_CHANNEL.get());
        gameplay::ballistics::tick_target_blocks(host);
        gameplay::gear::tick_grenades(
            host,
            &reg.settings,
            SMOKE_PARTICLE.get().copied(),
            CAMPFIRE_SMOKE_PARTICLE.get().copied(),
            CLOUD_PARTICLE.get().copied(),
            FLAME_PARTICLE.get().copied(),
            CRIT_PARTICLE.get().copied(),
            DRAGON_BREATH_PARTICLE.get().copied(),
            BLINDNESS_EFFECT.get().copied(),
            SLOWNESS_EFFECT.get().copied(),
            FLASHBANG_CHANNEL.get(),
            DECOY_SOUND_CHANNEL.get(),
            WORLD_FX_CHANNEL.get(),
        );
    }

    fn build_creative_mode_tab_contents(
        &self,
        host: &mut dyn ClientHost,
        event: &mut BuildCreativeModeTabContentsEvent<'_>,
    ) {
        if event.tab.starts_with("strikeforce:") {
            let reg = registry();
            populate_creative_tab(host, &reg, event.tab, event.items);
        }
    }

    fn item_tooltip(&self, host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
        let reg = registry();
        let use_key = host
            .mapping("key.use")
            .ok()
            .flatten()
            .map(|m| m.label)
            .unwrap_or_else(|| Text::literal("Use"));
        append_item_tooltip(&reg, event.stack, &use_key, event.lines);
        if let Some(vk) = VEST_ITEM_KEY.get().copied()
            && let Some((hp, max_hp)) = gameplay::armor::plate_hp_from_stack(event.stack, vk, &reg.settings)
        {
            let per = reg.settings.plate_hp_per_plate.max(1);
            let max_plates = reg.settings.plate_carrier_max_plates.max(1);
            let plates = hp.div_ceil(per);
            let col = if hp == 0 {
                0xFFFF_5555
            } else if hp < max_hp {
                0xFFFF_C857
            } else {
                0xFF4A_B8FF
            };
            event.lines.push((
                Text::literal(format!("Ballistic Plates: {hp} / {max_hp} HP  ({plates}/{max_plates})")),
                col,
            ));
            if hp < max_hp {
                event.lines.push((
                    Text::literal("Right-click with Ballistic Armor Plate to replenish"),
                    0xFFB8_C2CC,
                ));
            }
        } else if PLATE_ITEM_KEY.get().copied() == Some(event.stack.item()) {
            let per = reg.settings.plate_hp_per_plate.max(1);
            event.lines.push((
                use_key.append(Text::literal(format!(" while wearing Plate Carrier (+{per} Plate HP)"))),
                0xFF4A_B8FF,
            ));
        } else if NVG_ITEM_KEY.get().copied() == Some(event.stack.item()) {
            let nvg_label = host
                .mod_key(MOD_ID, KEY_NVG)
                .map(|(k, _)| k.strip_prefix("key.keyboard.").unwrap_or(&k).to_ascii_uppercase())
                .unwrap_or_else(|| "N".to_string());
            event.lines.push((
                Text::literal(format!("Wear on head & press [{nvg_label}] for Night Vision & IR Lasers")),
                0xFF58_FF88,
            ));
        }
    }

    fn gui_layer_pre(&self, _host: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
        if event.layer == "minecraft:crosshair" {
            let active = viewmodel()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active;
            if active {
                return Flow::Cancel;
            }
        }
        Flow::Continue
    }

    fn get_arm_pose(&self, _host: &dyn ClientHost, event: &mut GetArmPoseEvent<'_>) -> Option<ArmPose> {
        if gun_key_from_stack(event.stack).is_some() {
            Some(ArmPose::CrossbowHold)
        } else {
            None
        }
    }

    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        let st = state();
        let msg = if st.report.guns_loaded > 0 {
            format!(
                "[Minecraft: Strike Force] Loaded {} gunpack(s), {} weapon(s) in {:.1} ms. Open the Minecraft: Strike Force Creative tab to grab any gun & ammo!",
                st.report.packs_loaded, st.report.guns_loaded, st.elapsed_ms
            )
        } else {
            format!(
                "[Minecraft: Strike Force] No gunpacks found in '{}'. Drop any TaCZ .zip or TaC .jar there.",
                st.dir.display()
            )
        };
        if let Some(player) = host.player(event.player) {
            let reg = registry();
            if let Some(gkeys) = GRENADE_ITEM_KEYS.get() {
                gameplay::items::enforce_inventory_stack_limits(
                    host,
                    player,
                    &reg.settings,
                    gkeys,
                );
            }
            if let Some(chan) = CONFIG_HASH_CHANNEL.get() {
                let hash_bytes = st
                    .active_bundle
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .hash64()
                    .to_le_bytes()
                    .to_vec();
                let _ = chan.send(host, player, &hash_bytes);
            }
            let _ = player.tell(host, Text::literal(msg));
        }
    }

    fn screen_key_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if host.mod_screen() != Some(MOD_ID) {
            return Flow::Continue;
        }
        let reg = registry();
        let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
        if event.key == "key.keyboard.escape" {
            // Let Horizon close the mod screen natively and automatically re-grab the pointer!
            vm.attachment_menu_open = false;
            return Flow::Continue;
        }
        let att_key = host
            .mod_key(MOD_ID, KEY_ATTACHMENTS)
            .map(|(k, _)| k);
        if att_key.as_deref() == Some(event.key) {
            vm.attachment_menu_open = false;
            return Flow::Cancel;
        }
        if vm.handle_attachment_key(&reg, event.key) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        if host.mod_screen() == Some(MOD_ID) {
            let reg = registry();
            let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            if vm.active
                && vm.attachment_menu_open
                && let Some(gun) = vm.gun_id.and_then(|id| reg.gun(id))
            {
                let [sw, sh] = event.draw.size();
                render::hud::draw_attachment_menu(
                    &mut *event.draw,
                    sw as f32,
                    sh as f32,
                    &reg,
                    gun,
                    &vm.tactical.equipped_attachments,
                    vm.attachment_cursor,
                );
            }
        }
        // Always draw the blinding CS:GO flashbang overlay on top of EVERY open screen (ESC, Inventory,
        // Chat, Attachment Menu) so opening a menu can NEVER bypass a flashbang!
        let flash_alpha = current_flashbang_alpha();
        if flash_alpha > 0.005 {
            render::hud::draw_flashbang_overlay(&mut *event.draw, flash_alpha);
        }
    }

    fn mouse_button_pre(&self, host: &mut dyn ClientHost, event: &mut MouseButtonPreEvent) -> Flow {
        if !host.playing() {
            return Flow::Continue;
        }
        let fire_btn = bound_mod_mouse_button(host, KEY_FIRE, 0);
        let ads_btn = bound_mod_mouse_button(host, KEY_ADS, 1);
        let vanilla_attack = bound_vanilla_mouse_button(host, "key.attack");
        let vanilla_use = bound_vanilla_mouse_button(host, "key.use");
        let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
        if !vm.active {
            vm.lmb_held = false;
            vm.rmb_held = false;
            return Flow::Continue;
        }
        let mut handled = false;
        if Some(event.button) == fire_btn {
            vm.lmb_held = event.pressed;
            if event.pressed {
                vm.lmb_clicked = true;
            }
            handled = true;
        }
        if Some(event.button) == ads_btn {
            vm.rmb_held = event.pressed;
            handled = true;
        }
        if handled || Some(event.button) == vanilla_attack || Some(event.button) == vanilla_use {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        // Reset client-side state cleanly when disconnected or on the title screen (multiplayer-safe!).
        let local_player = host.local_player();
        if local_player.is_none() {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            if vm.active || !vm.casings.is_empty() || vm.nvg_enabled {
                *vm = ClientViewmodelState::default();
            }
            if let Some(hg) = HELD_GRENADE.get() {
                *hg.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            if let Some(fs) = FLASHBANG_STATE.get() {
                fs.lock().unwrap_or_else(|e| e.into_inner()).0 = 0.0;
            }
            if let Some(lp) = LAST_CAM_POS.get() {
                *lp.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            set_viewmodel_laser_view_ray(None);
            if let Some(cp) = CLIENT_PLATE_HP.get() {
                *cp.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            CONFIG_REQ_PENDING.store(false, Ordering::Relaxed);
            restore_local_config_if_synced();
            gameplay::gear::clear_client_world_fx();
            gameplay::kill_feed::clear_client_combat_hud();
            return;
        }

        // If the server's config hash differed on login, request the compressed session bundle now.
        if CONFIG_REQ_PENDING.swap(false, Ordering::Relaxed)
            && let Some(chan) = CONFIG_REQ_CHANNEL.get()
        {
            let _ = chan.send(host, &Vec::new());
        }

        let in_att_screen = host.mod_screen() == Some(MOD_ID);
        let playing = host.playing() || in_att_screen;
        {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            if in_att_screen {
                // Prevent stuck LMB/RMB when releasing mouse buttons while in the attachment menu!
                vm.lmb_held = false;
                vm.lmb_clicked = false;
                vm.rmb_held = false;
            } else if vm.attachment_menu_open && !host.playing() {
                vm.attachment_menu_open = false;
            }
        }
        let cam = host.camera();
        let (yaw_deg, pitch_deg, cam_pos, cam_eye_height, move_speed) = match cam.as_ref() {
            Some(c) => {
                let mut prev_pos = LAST_CAM_POS
                    .get_or_init(|| Mutex::new(None))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let speed = if !playing {
                    0.0
                } else if let Some(prev) = *prev_pos {
                    let dx = c.position[0] - prev[0];
                    let dz = c.position[2] - prev[2];
                    let dist = (dx * dx + dz * dz).sqrt() as f32;
                    if dist < 2.0 { (dist * 20.0).clamp(0.0, 10.0) } else { 0.0 }
                } else {
                    0.0
                };
                *prev_pos = Some(c.position);
                (c.yaw, c.pitch, c.position, c.eye_height, speed)
            }
            None => (0.0, 0.0, [0.0; 3], 1.62, 0.0),
        };
        let tactical_gloves = host.setting_bool(SETTING_TACTICAL_GLOVES).unwrap_or(true);
        let reg = registry();

        // Read local player's creative mode, exact main-hand item (`living().hand_item`),
        // selected hotbar slot, and inventory stacks (for counting matching Survival ammo).
        let (is_creative, selected_slot, held_stack, inv_stacks) = match local_player {
            Some(player) => (
                player.is_creative(host).unwrap_or(false),
                player.selected_slot(host),
                host.living(player.entity())
                    .and_then(|l| l.hand_item(host, Hand::Main)),
                player.inventory(host).unwrap_or_default(),
            ),
            None => (false, None, None, Vec::new()),
        };

        // Single authoritative source of truth for the held gun (never fought by `render_hand`'s
        // lagging vanilla hand-equip stack!). Runs once per tick so switching guns resets reload
        // & Minecraft item cooldown cleanly exactly ONCE.
        let held_gun_key = held_stack.as_ref().and_then(gun_key_from_stack);
        let saved_state = held_stack.as_ref().map(gun_state_from_stack);
        let held_grenade_kind = held_stack.as_ref().and_then(|s| {
            let item = s.item();
            GRENADE_ITEM_KEYS
                .get()?
                .iter()
                .position(|&k| k == item)
                .map(|i| i as u8)
        });
        {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            vm.sync_held_item(&reg, held_gun_key.as_deref(), saved_state, selected_slot);
            let light = vm.light_level;
            let mut hg = HELD_GRENADE
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *hg = held_grenade_kind.map(|kind| (kind, light, tactical_gloves));
        }

        let (lmb, rmb, has_laser, laser_max_dist, inventory_ammo, loose_ammo_btype, inventory_mags) = {
            let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            let (ammo, loose_bt, mags) = vm
                .gun_id
                .and_then(|id| reg.gun(id))
                .map(|gun| {
                    let loose = count_inventory_ammo(&inv_stacks, &gun.ammo_key);
                    let first_bt = inv_stacks
                        .iter()
                        .find(|s| ammo_key_from_stack(s).as_deref() == Some(gun.ammo_key.as_str()))
                        .map(|s| ammo_type_from_stack(s, &gun.ammo_key))
                        .unwrap_or_else(|| BulletType::default_for_caliber(&gun.ammo_key));
                    let mut m_list: Vec<(u16, Vec<BulletType>)> = inv_stacks
                        .iter()
                        .filter_map(mag_state_from_stack)
                        .filter(|m| {
                            m.ammo_key == gun.ammo_key
                                && (gun.mag_style.is_empty() || m.mag_style == gun.mag_style)
                                && m.rounds > 0
                        })
                        .map(|m| (m.rounds, m.rounds_vec()))
                        .collect();
                    m_list.sort_by(|a, b| b.0.cmp(&a.0));
                    (loose, first_bt, m_list)
                })
                .unwrap_or((0, BulletType::Fmj, Vec::new()));
            let long_laser = vm.tactical.att_stats.scoped_override || vm.tactical.att_stats.ir_vision;
            (
                vm.lmb_held,
                vm.rmb_held,
                vm.active && vm.laser_enabled && vm.tactical.att_stats.laser_color.is_some(),
                if long_laser { 64.0_f32 } else { 18.0_f32 },
                ammo,
                loose_bt,
                mags,
            )
        };

        // Raycast laser beam distance against solid walls along the live laser ray (also refreshed every
        // render frame inside `render_hand` at full 60–240+ FPS so the 3×3 star never lags!).
        let (laser_hit_dist, laser_hit_world) = if playing && has_laser {
            raycast_laser_for_frame(host, cam_pos, yaw_deg, pitch_deg, laser_max_dist)
        } else {
            (laser_max_dist, None)
        };

        let mod_fire = host.is_down(MOD_ID, KEY_FIRE);
        let mod_ads = host.is_down(MOD_ID, KEY_ADS);
        // Require wearing `strikeforce:nvg_goggles` in the Helmet slot (`EquipmentSlot::Head`) to toggle `[N]` NVG!
        let wearing_nvg = if let Some(nk) = NVG_ITEM_KEY.get().copied()
            && let Some(player) = local_player
            && let Some(living) = host.living(player.entity())
            && let Some(head_stack) = living.equipment(host, EquipmentSlot::Head)
        {
            head_stack.item() == nk
        } else {
            false
        };
        static PREV_NVG_KEY: AtomicBool = AtomicBool::new(false);
        let nvg_now = playing && host.is_down(MOD_ID, KEY_NVG);
        let nvg_prev = PREV_NVG_KEY.swap(nvg_now, Ordering::Relaxed);
        {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            if !wearing_nvg {
                vm.nvg_enabled = false;
            } else if nvg_now && !nvg_prev {
                vm.nvg_enabled = !vm.nvg_enabled;
            }
        }
        // Track worn Tactical Plate Carrier integrity via `EquipmentSlot::Chest` (works on BOTH clients and local servers!).
        {
            let worn_plate = if let Some(vk) = VEST_ITEM_KEY.get().copied()
                && let Some(player) = local_player
                && let Some(living) = host.living(player.entity())
                && let Some(chest_stack) = living.equipment(host, EquipmentSlot::Chest)
            {
                gameplay::armor::plate_hp_from_stack(&chest_stack, vk, &reg.settings)
            } else {
                None
            };
            *CLIENT_PLATE_HP
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = worn_plate;
        }

        let inputs = ClientInputs {
            playing,
            ads_held: rmb || mod_ads,
            fire_held: lmb || mod_fire,
            reload: host.is_down(MOD_ID, KEY_RELOAD),
            unload: host.is_down(MOD_ID, KEY_UNLOAD),
            mag_check: host.is_down(MOD_ID, KEY_MAG_CHECK),
            clear_jam: host.is_down(MOD_ID, KEY_CLEAR_JAM),
            fire_mode: host.is_down(MOD_ID, KEY_FIRE_MODE),
            attachments_key: host.is_down(MOD_ID, KEY_ATTACHMENTS),
            cant_left: host.is_down(MOD_ID, KEY_CANT_LEFT),
            cant_right: host.is_down(MOD_ID, KEY_CANT_RIGHT),
            laser_toggle: host.is_down(MOD_ID, KEY_LASER_TOGGLE),
            yaw_deg,
            pitch_deg,
            cam_pos,
            cam_eye_height,
            move_speed,
            is_creative,
            inventory_ammo,
            loose_ammo_btype,
            inventory_mags,
            laser_hit_dist,
            laser_hit_world,
            flashed: current_flashbang_alpha() > 0.25,
        };

        let actions = {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            vm.tactical_gloves = tactical_gloves;
            vm.tick_inputs(&reg, inputs)
        };

        // Update world-space casing floor heights only for still-moving casings (skip resting casings!).
        if playing
            && let Some(player) = local_player
            && let Some(level) = player.entity().level(host)
        {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            for c in &mut vm.casings {
                if c.vel.length_squared() < 1e-5 && (c.world_pos.y - c.floor_y).abs() < 0.05 {
                    continue;
                }
                let p = [c.world_pos.x, c.world_pos.y, c.world_pos.z];
                if let Some(hit) = level.clip(
                    host,
                    [p[0], p[1] + 0.25, p[2]],
                    [p[0], p[1] - 64.0, p[2]],
                    ClipBlock::Collider,
                    ClipFluid::None,
                ) && !hit.miss
                {
                    c.floor_y = hit.location[1] + 0.015;
                } else {
                    c.floor_y = -1000.0;
                }
            }
        }

        // Send authoritative shot / mechanical sound / cooldown & ammo sync packets to server (lock released!).
        if let Some(pkt) = actions.shoot
            && let Some(chan) = SHOOT_CHANNEL.get()
        {
            let _ = chan.send(host, &pkt.encode());
        }
        if let Some(cue) = actions.sound
            && let Some(chan) = SOUND_CHANNEL.get()
        {
            let _ = chan.send(host, &vec![cue as u8]);
        }
        if let Some(chan) = GUN_SYNC_CHANNEL.get() {
            for pkt in actions.sync_packets {
                let _ = chan.send(host, &pkt.encode());
            }
        }

        // Apply real persistent upward camera recoil climb.
        if (actions.aim_climb_yaw.abs() > 1e-4 || actions.aim_climb_pitch.abs() > 1e-4)
            && let Some(ref cam) = cam
        {
            let new_yaw = cam.yaw + actions.aim_climb_yaw;
            let new_pitch = (cam.pitch - actions.aim_climb_pitch).clamp(-89.5, 89.5);
            let _ = host.set_local_rotation(new_yaw, new_pitch);
        }

        // Sync Horizon's native mod screen with `attachment_menu_open`:
        // - Opening grabs the pointer (hidden cursor, zero camera rotation on arrow keys).
        // - Pressing ESC natively closes the mod screen and automatically re-grabs the pointer!
        // - Pressing [Z] again closes the mod screen and re-grabs the pointer!
        let want_open = viewmodel()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .attachment_menu_open;
        if want_open && !in_att_screen {
            let _ = host.mod_screen_open(MOD_ID);
        } else if !want_open && in_att_screen {
            host.mod_screen_close(MOD_ID);
        }
    }

    fn render_hand(&self, host: &dyn ClientHost, event: &mut RenderHandEvent<'_, '_>) -> Flow {
        if event.render.hand != Hand::Main {
            return Flow::Continue;
        }
        let packed = event.draw.light();
        let sky_or_b0 = (packed & 0xFF) as f32 / 240.0;
        let blk_or_b1 = ((packed >> 8) & 0xFF) as f32 / 240.0;
        let hi_b2 = ((packed >> 16) & 0xFF) as f32 / 240.0;
        let light_level = sky_or_b0.max(blk_or_b1).max(hi_b2).clamp(0.14, 1.0);

        // Update interpolated camera pose & live laser raycast at full render framerate (60–240+ FPS)
        // so world-space casings, muzzle smoke, and the 3×3 laser contact star track with zero 20 Hz lag!
        let frame_cam = host.camera();
        let (should_raycast, laser_max_dist) = {
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            vm.light_level = light_level;
            if let Some(ref c) = frame_cam {
                vm.update_frame_camera(c.position, c.eye_height, c.yaw, c.pitch);
            }
            let active_laser = vm.active
                && vm.playing
                && vm.laser_enabled
                && vm.tactical.att_stats.laser_color.is_some();
            let max_d = if vm.tactical.att_stats.scoped_override || vm.tactical.att_stats.ir_vision {
                64.0_f32
            } else {
                18.0_f32
            };
            (active_laser, max_d)
        };
        if should_raycast && let Some(ref c) = frame_cam {
            let (dist, hit_world) =
                raycast_laser_for_frame(host, c.position, c.yaw, c.pitch, laser_max_dist);
            let mut vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            vm.update_frame_laser_hit(dist, hit_world);
        }
        let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
        let has_grenade = HELD_GRENADE
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        if vm.active || has_grenade {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        if host.playing() {
            let reg = registry();
            let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
            let ir_optic_scoped = vm.active
                && vm.tactical.att_stats.ir_vision
                && vm.motion.smooth_ads() > reg.settings.scope_hide_ads;
            if vm.nvg_enabled || ir_optic_scoped {
                render::hud::draw_nvg_overlay(&mut *event.draw, ir_optic_scoped);
            }
            if vm.active
                && let Some(gun) = vm.gun_id.and_then(|id| reg.gun(id))
            {
                render::hud::draw_tactical_hud(
                    &mut *event.draw,
                    gun,
                    &vm.tactical,
                    &reg.settings,
                    vm.motion.smooth_ads(),
                    vm.motion.recoil_pitch,
                    vm.hitmarker_timer,
                    vm.hitmarker_headshot,
                );
            }
            if let Some((plate_hp, max_hp)) = *CLIENT_PLATE_HP
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
            {
                render::hud::draw_plate_carrier_hud(
                    &mut *event.draw,
                    plate_hp,
                    max_hp,
                    reg.settings.plate_carrier_max_plates,
                    reg.settings.plate_hp_per_plate,
                );
            }
            // Suppression (near-miss) and incoming damage combat edge vignettes.
            let (supp_a, dmg_a) = gameplay::kill_feed::sample_client_vignettes();
            let supp_eff = if reg.settings.enable_suppression_vignette { supp_a } else { 0.0 };
            let dmg_eff = if reg.settings.enable_damage_vignette { dmg_a } else { 0.0 };
            if supp_eff > 0.01 || dmg_eff > 0.01 {
                render::hud::draw_combat_vignettes(&mut *event.draw, supp_eff, dmg_eff);
            }
            // CS:GO-style top-right Kill Feed banners.
            if reg.settings.enable_kill_feed {
                let entries = gameplay::kill_feed::snapshot_client_kill_feed(
                    reg.settings.kill_feed_duration_secs,
                    reg.settings.kill_feed_max_entries.clamp(1, 12) as usize,
                );
                if !entries.is_empty() {
                    render::hud::draw_kill_feed(
                        &mut *event.draw,
                        &entries,
                        reg.settings.kill_feed_duration_secs,
                    );
                }
            }
            // Draw flashbang overlay here ONLY while actively playing; when a menu/screen is open,
            // `screen_render_post` draws it once so it never double-composites!
            let flash_alpha = current_flashbang_alpha();
            if flash_alpha > 0.005 {
                render::hud::draw_flashbang_overlay(&mut *event.draw, flash_alpha);
            }
        }
    }

    fn camera_shake(&self, _host: &dyn ClientHost, event: &mut CameraShakeEvent) {
        let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
        if !vm.active {
            return;
        }
        let (pitch, yaw, roll, offset) = vm.motion.camera_shake();
        event.shake.pitch += pitch;
        event.shake.yaw += yaw;
        event.shake.roll += roll;
        event.shake.offset[0] += offset[0];
        event.shake.offset[1] += offset[1];
        event.shake.offset[2] += offset[2];
    }

    fn zoom(&self, _host: &dyn ClientHost, _: &mut ZoomEvent) -> Option<mod_api::Zoom> {
        let reg = registry();
        let vm = viewmodel().lock().unwrap_or_else(|e| e.into_inner());
        vm.zoom_view(&reg)
    }
}
