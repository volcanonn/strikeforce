//! Unified, compact weapon, ammo, and tactical specification types.
//!
//! All hot-path lookups use dense `u32` handle IDs (`GunId`, `AmmoId`, `AttachmentId`)
//! so gameplay and rendering code index directly into contiguous slices with zero
//! string hashing or heap allocation per frame.

use glam::Vec3;

/// Dense handle into `GunpackRegistry::guns`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GunId(pub u32);

/// Source format of a loaded gunpack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackFormat {
    /// Timeless and Classics Zero (`.zip` gunpack or `.jar` containing `assets/tacz/custom/*`).
    TaCZ,
    /// Timeless and Classics Classic (`tac-*.jar` with `data/tac/guns/*.json` and `.gltf` animations).
    TaCClassic,
}

/// Mechanical cycling behavior of a firearm after each shot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionType {
    /// Semi-auto, burst, or full-auto self-loading firearm (ejects casing immediately on fire).
    #[default]
    Auto,
    /// Manual bolt-action rifle (cycles bolt + ejects casing mid-stroke after each shot).
    Bolt,
    /// Manual pump-action shotgun (pumps forend + ejects shell mid-stroke after each shot).
    Pump,
    /// Break-action double-barrel shotgun (ejects spent shells simultaneously on reload).
    Break,
    /// Double-action revolver (rotating cylinder, no +1 chamber, no semi-auto stovepipe jams).
    Revolver,
}

impl ActionType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bolt => "bolt",
            Self::Pump => "pump",
            Self::Break => "break",
            Self::Revolver => "revolver",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "bolt" => Self::Bolt,
            "pump" => Self::Pump,
            "break" => Self::Break,
            "revolver" => Self::Revolver,
            _ => Self::Auto,
        }
    }
}

/// Data-driven attachment definition loaded from `config/strikeforce/attachments.json`.
#[derive(Clone, Debug)]
pub struct AttachmentDef {
    pub id: String,
    pub display_name: String,
    pub slot: String,
    /// Part model keys from the gun's `part_models` rendered when this attachment is mounted.
    pub part_models: Box<[String]>,
    /// Optional default part model key hidden when this attachment is mounted (e.g. `"mag_standard"`).
    pub replaces_part: Option<String>,
    pub pros: String,
    pub cons: String,
    pub recoil_pitch_scale: f32,
    pub recoil_yaw_scale: f32,
    pub ads_time_scale: f32,
    pub reload_speed_scale: f32,
    pub mag_capacity_scale: f32,
    pub hipfire_spread_scale: f32,
    pub ads_spread_scale: f32,
    pub walk_bob_scale: f32,
    pub recoil_recovery_scale: f32,
    pub fouling_scale: f32,
    pub jam_chance_scale: f32,
    pub falloff_range_scale: f32,
    pub fire_volume_scale: f32,
    pub muzzle_flash_scale: f32,
    pub zoom_scale: f32,
    pub ads_y_offset: f32,
    pub ads_z_offset: f32,
    pub reticle_y_offset: f32,
    /// Optional canted ADS roll in degrees (e.g. `38.0` for tactical PEQ-15 laser point-shooting).
    pub canted_roll_deg: f32,
    /// Optional standalone 3D optic model entry path inside the gunpack (mounted at `gun.ads.scope_mount`).
    pub optic_model: Option<String>,
    /// Y-axis rotation in degrees to align the optic model forward along `-Z` (e.g. `-90.0` for Coyote).
    pub optic_rot_y_deg: f32,
    /// Visual scale factor applied to the standalone optic model on top of `gun.ads.scope_mount[3]`.
    pub optic_scale: f32,
    /// Blockbench texel Y coordinate of the optic's Picatinny rail clamp seating plane.
    pub optic_rail_y: f32,
    /// Blockbench texel Y coordinate of the optic's glass window / lens center.
    pub optic_window_y: f32,
    /// Optional glowing 3D tactical laser beam RGB color (`0xRRGGBB`).
    pub laser_color: Option<u32>,
    /// When true, this laser beam is Infrared-only (invisible to the naked eye; visible via NVG or IR optic!).
    pub laser_ir_only: bool,
    /// When true, aiming through this optic enables Infrared / Night Vision sight (reveals IR lasers!).
    pub ir_vision: bool,
    /// Optional 3D gunskin part key (replaces the gun's base body mesh when equipped).
    pub skin_part: Option<String>,
    /// When true, ADS uses the full-screen magnified optical scope overlay even on non-sniper guns.
    pub scoped_override: bool,
    pub silenced: bool,
    pub red_dot: bool,
}

/// Pre-multiplied combined stats of all currently mounted attachments on the active weapon.
/// Recomputed only on equip or attachment toggle so per-frame hot paths stay zero-allocation.
#[derive(Clone, Copy, Debug)]
pub struct AttachmentStats {
    pub recoil_pitch_scale: f32,
    pub recoil_yaw_scale: f32,
    pub ads_time_scale: f32,
    pub reload_speed_scale: f32,
    pub mag_capacity_scale: f32,
    pub hipfire_spread_scale: f32,
    pub ads_spread_scale: f32,
    pub walk_bob_scale: f32,
    pub recoil_recovery_scale: f32,
    pub fouling_scale: f32,
    pub jam_chance_scale: f32,
    pub falloff_range_scale: f32,
    pub fire_volume_scale: f32,
    pub muzzle_flash_scale: f32,
    pub zoom_scale: f32,
    pub ads_y_offset: f32,
    pub ads_z_offset: f32,
    pub reticle_y_offset: f32,
    pub canted_roll_deg: f32,
    pub laser_color: Option<u32>,
    pub laser_ir_only: bool,
    pub ir_vision: bool,
    pub scoped_override: bool,
    pub silenced: bool,
    pub red_dot: bool,
}

impl Default for AttachmentStats {
    fn default() -> Self {
        Self {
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
            laser_color: None,
            laser_ir_only: false,
            ir_vision: false,
            scoped_override: false,
            silenced: false,
            red_dot: false,
        }
    }
}

impl AttachmentStats {
    pub fn compute<'a>(defs: impl Iterator<Item = &'a AttachmentDef>) -> Self {
        let mut s = Self::default();
        for d in defs {
            s.recoil_pitch_scale *= d.recoil_pitch_scale;
            s.recoil_yaw_scale *= d.recoil_yaw_scale;
            s.ads_time_scale *= d.ads_time_scale;
            s.reload_speed_scale *= d.reload_speed_scale;
            s.mag_capacity_scale *= d.mag_capacity_scale;
            s.hipfire_spread_scale *= d.hipfire_spread_scale;
            s.ads_spread_scale *= d.ads_spread_scale;
            s.walk_bob_scale *= d.walk_bob_scale;
            s.recoil_recovery_scale *= d.recoil_recovery_scale;
            s.fouling_scale *= d.fouling_scale;
            s.jam_chance_scale *= d.jam_chance_scale;
            s.falloff_range_scale *= d.falloff_range_scale;
            s.fire_volume_scale *= d.fire_volume_scale;
            s.muzzle_flash_scale *= d.muzzle_flash_scale;
            s.zoom_scale *= d.zoom_scale;
            s.ads_y_offset += d.ads_y_offset;
            s.ads_z_offset += d.ads_z_offset;
            s.reticle_y_offset += d.reticle_y_offset;
            s.canted_roll_deg += d.canted_roll_deg;
            if d.laser_color.is_some() {
                s.laser_color = d.laser_color;
                s.laser_ir_only = d.laser_ir_only;
            }
            s.ir_vision |= d.ir_vision;
            s.scoped_override |= d.scoped_override;
            s.silenced |= d.silenced;
            s.red_dot |= d.red_dot;
        }
        // Guard only against negative / zero-division values; keep config values verbatim!
        s.recoil_pitch_scale = s.recoil_pitch_scale.max(0.0);
        s.recoil_yaw_scale = s.recoil_yaw_scale.max(0.0);
        s.ads_time_scale = s.ads_time_scale.max(0.05);
        s.reload_speed_scale = s.reload_speed_scale.max(0.05);
        s.mag_capacity_scale = s.mag_capacity_scale.max(0.05);
        s.hipfire_spread_scale = s.hipfire_spread_scale.max(0.0);
        s.ads_spread_scale = s.ads_spread_scale.max(0.0);
        s.walk_bob_scale = s.walk_bob_scale.max(0.0);
        s.recoil_recovery_scale = s.recoil_recovery_scale.max(0.05);
        s.fouling_scale = s.fouling_scale.max(0.0);
        s.jam_chance_scale = s.jam_chance_scale.max(0.0);
        s.falloff_range_scale = s.falloff_range_scale.max(0.05);
        s.fire_volume_scale = s.fire_volume_scale.max(0.0);
        s.muzzle_flash_scale = s.muzzle_flash_scale.max(0.0);
        s.zoom_scale = s.zoom_scale.max(0.05);
        s
    }

    #[inline]
    pub fn effective_mag_capacity(self, base: u16) -> u16 {
        ((base as f32 * self.mag_capacity_scale).round() as u16).max(1)
    }
}

/// Supported fire modes on a firearm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FireMode {
    Safe = 0,
    Semi = 1,
    Burst = 2,
    Auto = 3,
}

/// Compact bitmask of available fire modes on a weapon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FireModeMask(pub u8);

impl FireModeMask {
    pub const SAFE: u8 = 1 << 0;
    pub const SEMI: u8 = 1 << 1;
    pub const BURST: u8 = 1 << 2;
    pub const AUTO: u8 = 1 << 3;

    #[inline]
    pub const fn new(bits: u8) -> Self {
        Self(bits)
    }

    #[inline]
    pub const fn contains(self, mode: FireMode) -> bool {
        (self.0 & (1 << (mode as u8))) != 0
    }

    #[inline]
    pub const fn default_mode(self) -> FireMode {
        if self.contains(FireMode::Auto) {
            FireMode::Auto
        } else if self.contains(FireMode::Burst) {
            FireMode::Burst
        } else if self.contains(FireMode::Semi) {
            FireMode::Semi
        } else {
            FireMode::Safe
        }
    }
}

/// Firing cadence, spread, and recoil tuning.
#[derive(Clone, Copy, Debug)]
pub struct FireStats {
    /// Rounds per minute.
    pub rpm: f32,
    /// Available fire modes.
    pub modes: FireModeMask,
    /// Rounds fired per burst when in `FireMode::Burst`.
    pub burst_count: u8,
    /// Vertical recoil kick in degrees per shot.
    pub recoil_pitch: f32,
    /// Max horizontal recoil sway in degrees per shot.
    pub recoil_yaw: f32,
    /// Backward viewmodel kick impulse.
    pub recoil_kick: f32,
    /// Multiplier applied to recoil while aiming down sights (0.0..=1.0).
    pub ads_recoil_scale: f32,
    /// Base hipfire spread in degrees.
    pub hipfire_spread: f32,
    /// Spread in degrees while aiming down sights.
    pub ads_spread: f32,
    /// Additional spread while moving.
    pub move_inaccuracy: f32,
    /// Weapon mass in kilograms (affects ADS speed, sway, and recoil damping).
    pub weight_kg: f32,
}

impl Default for FireStats {
    fn default() -> Self {
        Self {
            rpm: 600.0,
            modes: FireModeMask::new(FireModeMask::SEMI | FireModeMask::AUTO),
            burst_count: 3,
            recoil_pitch: 2.2,
            recoil_yaw: 1.2,
            recoil_kick: 1.0,
            ads_recoil_scale: 0.45,
            hipfire_spread: 3.5,
            ads_spread: 0.25,
            move_inaccuracy: 0.75,
            weight_kg: 3.5,
        }
    }
}

/// Projectile ballistics and damage profile.
#[derive(Clone, Copy, Debug)]
pub struct Ballistics {
    /// Base body-shot damage (in Minecraft half-hearts).
    pub damage: f32,
    /// Fraction of armor ignored (0.0..=1.0).
    pub armor_ignore: f32,
    /// Headshot damage multiplier.
    pub headshot_multiplier: f32,
    /// Muzzle velocity in blocks per tick.
    pub speed: f32,
    /// Projectile lifetime in ticks.
    pub life_ticks: u16,
    /// Pellets per shot (1 for rifles/pistols, >1 for shotguns).
    pub pellets: u8,
    /// Distance (blocks) where damage falloff begins.
    pub falloff_start: f32,
    /// Distance (blocks) where damage reaches `min_falloff_scale`.
    pub falloff_end: f32,
    /// Minimum damage multiplier at max falloff.
    pub min_falloff_scale: f32,
    /// High-explosive warhead blast radius in blocks (`0.0` for standard bullets, e.g. `5.5` for RPG-7).
    pub explosive_radius: f32,
}

impl Default for Ballistics {
    fn default() -> Self {
        Self {
            damage: 7.0,
            armor_ignore: 0.25,
            headshot_multiplier: 1.75,
            speed: 16.0,
            life_ticks: 20,
            pellets: 1,
            falloff_start: 24.0,
            falloff_end: 96.0,
            min_falloff_scale: 0.35,
            explosive_radius: 0.0,
        }
    }
}

/// Magazine & Ready-or-Not reload specification.
#[derive(Clone, Copy, Debug)]
pub struct ReloadSpec {
    /// Whether the weapon takes detachable magazines (true) vs internal tube/cylinder (false).
    pub mag_fed: bool,
    /// Standard magazine capacity (excluding chambered `+1`).
    pub mag_capacity: u16,
    /// Whether a round can remain in the chamber during a tactical reload (`capacity + 1`).
    pub supports_chamber_round: bool,
    /// Tactical reload duration in ticks (mag swap while chambered).
    pub tactical_reload_ticks: u16,
    /// Empty reload duration in ticks (mag swap + bolt/slide rack).
    pub empty_reload_ticks: u16,
    /// Fast/emergency drop-mag reload multiplier (e.g. 0.72x).
    pub speed_reload_scale: f32,
}

impl Default for ReloadSpec {
    fn default() -> Self {
        Self {
            mag_fed: true,
            mag_capacity: 30,
            supports_chamber_round: true,
            tactical_reload_ticks: 36,
            empty_reload_ticks: 52,
            speed_reload_scale: 0.72,
        }
    }
}

/// Ready-or-Not style malfunction / jamming tuning.
#[derive(Clone, Copy, Debug)]
pub struct JamSpec {
    /// Base malfunction probability per shot when clean (e.g. 0.002 = 0.2%).
    pub base_jam_chance: f32,
    /// Additional jam chance per unit of accumulated fouling/heat (0.0..=1.0).
    pub heat_jam_scale: f32,
    /// Time in ticks required to clear a malfunction (tap-rack).
    pub clear_jam_ticks: u16,
}

impl Default for JamSpec {
    fn default() -> Self {
        Self {
            base_jam_chance: 0.0025,
            heat_jam_scale: 0.015,
            clear_jam_ticks: 22,
        }
    }
}

/// Aim-down-sights camera and viewmodel tuning.
#[derive(Clone, Copy, Debug)]
pub struct AdsSpec {
    /// FOV multiplier when aiming (e.g. 0.8 = slight iron-sight zoom).
    pub fov_scale: f32,
    /// Time to transition from hip to ADS in ticks.
    pub ads_ticks: u8,
    /// Sight alignment offset in model space.
    pub sight_offset: Vec3,
    /// Muzzle flash position in model space.
    pub muzzle_offset: Vec3,
    /// Per-gun `firstperson_righthand` display translation (in texels, 16 per block).
    pub fp_translation: Vec3,
    /// Per-gun `firstperson_righthand` display rotation (degrees).
    pub fp_rotation: Vec3,
    /// Per-gun `firstperson_righthand` display scale.
    pub fp_scale: Vec3,
    /// Normalized first-person hipfire viewmodel offset (editable directly in `weapons.json`).
    pub hip_offset: Vec3,
    /// Normalized first-person ADS viewmodel offset (editable directly in `weapons.json`).
    pub ads_offset: Vec3,
    /// Optional first-person arm offset `[x, y, z]` in viewmodel space (editable directly in `weapons.json`).
    pub arm_offset: Vec3,
    /// When true, ADS uses a full-screen optical sniper scope overlay instead of iron/red-dot sights.
    pub scoped: bool,
    /// Optional 3D optic rail mount `[x, y, z, scale]` in model texels (editable in `weapons.json`).
    pub scope_mount: Option<[f32; 4]>,
    /// Keep `rail_scope` visible when using Standard iron sights (set by converter when iron sight rests on the rail, e.g. AA-12).
    pub keep_rail_with_iron_sight: bool,
}

impl Default for AdsSpec {
    fn default() -> Self {
        Self {
            fov_scale: 0.82,
            ads_ticks: 4,
            sight_offset: Vec3::ZERO,
            muzzle_offset: Vec3::new(0.0, 0.5, -1.2),
            fp_translation: Vec3::new(-6.75, 3.75, -2.75),
            fp_rotation: Vec3::ZERO,
            fp_scale: Vec3::ONE,
            hip_offset: Vec3::new(0.24, -0.24, -0.78),
            ads_offset: Vec3::new(0.0, -0.12, -0.46),
            arm_offset: Vec3::ZERO,
            scoped: false,
            scope_mount: None,
            keep_rail_with_iron_sight: false,
        }
    }
}

/// Logical sound references (resolved against the pack's sound index).
#[derive(Clone, Debug, Default)]
pub struct SoundSet {
    pub fire: Option<String>,
    pub silenced_fire: Option<String>,
    pub dry_fire: Option<String>,
    pub reload_tactical: Option<String>,
    pub reload_empty: Option<String>,
    pub draw: Option<String>,
    pub inspect: Option<String>,
    pub bolt_rack: Option<String>,
}

/// Archive-relative asset paths for lazy on-demand loading.
#[derive(Clone, Debug, Default)]
pub struct AssetRefs {
    /// Primary model entry path inside the pack archive.
    pub model: Option<String>,
    /// Optional extra part models (used by TaC Classic for bolt, mags, muzzle, stock, scope).
    pub part_models: Box<[(String, String)]>,
    /// Primary texture entry path inside the pack archive.
    pub texture: Option<String>,
    /// Named animation entry paths (`"reload_tactical"`, `"reload_empty"`, `"draw"`, `"inspect"`, `"idle"`, `"shoot"`, etc.).
    pub animations: Box<[(String, String)]>,
}

/// How a firearm feeds ammunition during reloads (stored per-weapon in `weapons.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FeedMode {
    /// Detachable box/stick/drum magazine (`strikeforce:magazine`, max stack 1).
    #[default]
    Mag,
    /// Direct loose shells/cartridges (`strikeforce:shotgun_shell`, max stack 16).
    Shell,
}

impl FeedMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mag => "mag",
            Self::Shell => "shell",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "shell" | "loose" | "tube" => Self::Shell,
            _ => Self::Mag,
        }
    }
}

/// Complete unified definition of a loaded firearm.
#[derive(Clone, Debug)]
pub struct GunDef {
    pub id: GunId,
    /// Namespaced identifier, e.g. `"tacz:ak47"` or `"tac:ak47"`.
    pub key: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Weapon category (e.g. `"rifle"`, `"pistol"`, `"smg"`, `"shotgun"`, `"sniper"`).
    pub category: String,
    /// Mechanical action type (`Auto`, `Bolt`, or `Pump`).
    pub action_type: ActionType,
    /// Ammunition feed type (`Mag` for detachable magazines, `Shell` for tube-fed shotguns).
    pub feed_mode: FeedMode,
    /// Magazine icon/family style (`"rifle_ak"`, `"rifle_stanag"`, `"smg_stick"`, `"pistol"`, `"drum"`, `"box"`, `"sniper"`).
    pub mag_style: String,
    /// Namespaced ammo identifier, e.g. `"tac:762x39"` or `"tacz:762x39"`.
    pub ammo_key: String,
    /// Index of the owning pack in `GunpackRegistry::packs`.
    pub pack_index: u16,
    pub format: PackFormat,
    pub fire: FireStats,
    pub ballistics: Ballistics,
    pub reload: ReloadSpec,
    pub jam: JamSpec,
    pub ads: AdsSpec,
    pub sounds: SoundSet,
    /// Attachment IDs (from `config/strikeforce/attachments.json`) compatible with this gun.
    pub allowed_attachments: Box<[String]>,
    pub assets: AssetRefs,
}

/// Global tactical, viewmodel, throwable, stack-size, and Ammo Box settings loaded verbatim from
/// `config/strikeforce/settings.json` so players & server admins can tune every mechanic without recompiling!
#[derive(Clone, Debug)]
pub struct ModSettings {
    pub ammo_stack_size: u8,
    pub shotgun_shell_stack_size: u8,
    pub rpg_rocket_stack_size: u8,
    pub throwable_stack_size: u8,
    /// Policy when a server lowers stack limits and a player holds an oversized stack:
    /// `"truncate"` (default), `"keep"`, or `"split_or_drop"`.
    pub stack_overflow_policy: String,
    pub enable_subsonic_trails: bool,
    pub enable_survival_crafting: bool,
    pub bolt_cycle_secs: f32,
    pub pump_cycle_secs: f32,
    pub shell_reload_secs: f32,
    pub unload_secs: f32,
    pub fouling_per_shot: f32,
    pub fouling_cool_per_sec: f32,
    pub max_jam_chance: f32,
    pub cant_angle_deg: f32,
    pub viewmodel_fov_deg: f32,
    pub scope_hide_ads: f32,
    pub holo_dot_ads: f32,
    pub throw_cooldown_ticks: u64,
    pub throw_gravity: f64,
    pub throw_speed: f64,
    pub frag_damage: f32,
    pub frag_radius: f64,
    pub frag_fuse_ticks: u16,
    pub stun_radius: f64,
    pub stun_fuse_ticks: u16,
    pub smoke_duration_ticks: u16,
    pub smoke_fuse_ticks: u16,
    pub decoy_duration_ticks: u16,
    pub decoy_fuse_ticks: u16,
    pub decoy_sound_gun: String,
    pub molotov_burn_ticks: u16,
    pub molotov_trail_delay_ticks: u16,
    pub molotov_arc_max_ticks: u16,
    pub ammo_box_mags: u32,
    pub ammo_box_loose: u32,
    pub ammo_box_shells: u32,
    // HUD & Bundle-style Magazine settings
    pub mag_hud_color_by_ammo_type: bool,
    pub mag_tooltip_show_contents: bool,
    // Tactical Plate Carrier / Armor settings
    pub plate_carrier_max_plates: u8,
    pub plate_hp_per_plate: u16,
    pub plate_base_absorb_fraction: f32,
    pub plate_ap_bypass_scale: f32,
    // Combat Feedback & Scaling (Phase 3)
    pub global_headshot_multiplier: f32,
    pub armor_penetration_scale: f32,
    pub enable_suppression_vignette: bool,
    pub enable_damage_vignette: bool,
    // CS:GO-style Kill Feed & Custom Chat Format (Phase 3)
    pub enable_kill_feed: bool,
    pub kill_feed_show_mobs: bool,
    pub kill_feed_duration_secs: f32,
    pub kill_feed_max_entries: u8,
    pub enable_custom_kill_messages: bool,
    /// Minecraft tellraw-style JSON text format string with `{killer}`, `{weapon}`, `{modifiers}`, `{victim}`.
    pub kill_feed_format_json: String,
    pub kf_show_headshot: bool,
    pub kf_show_wallbang: bool,
    pub kf_show_through_smoke: bool,
    pub kf_show_flashed: bool,
    pub kf_show_noscope: bool,
    pub kf_show_explosive: bool,
    pub kf_show_blaze: bool,
}

impl Default for ModSettings {
    fn default() -> Self {
        Self {
            ammo_stack_size: 16,
            shotgun_shell_stack_size: 16,
            rpg_rocket_stack_size: 1,
            throwable_stack_size: 4,
            stack_overflow_policy: "truncate".to_string(),
            enable_subsonic_trails: true,
            enable_survival_crafting: true,
            bolt_cycle_secs: 0.72,
            pump_cycle_secs: 0.56,
            shell_reload_secs: 0.42,
            unload_secs: 0.45,
            fouling_per_shot: 0.022,
            fouling_cool_per_sec: 0.015,
            max_jam_chance: 0.22,
            cant_angle_deg: 38.0,
            viewmodel_fov_deg: 62.0,
            scope_hide_ads: 0.72,
            holo_dot_ads: 0.35,
            throw_cooldown_ticks: 10,
            throw_gravity: 0.028,
            throw_speed: 1.15,
            frag_damage: 22.0,
            frag_radius: 7.5,
            frag_fuse_ticks: 70,
            stun_radius: 10.5,
            stun_fuse_ticks: 50,
            smoke_duration_ticks: 880,
            smoke_fuse_ticks: 56,
            decoy_duration_ticks: 200,
            decoy_fuse_ticks: 54,
            decoy_sound_gun: "tac:ak47".to_string(),
            molotov_burn_ticks: 140,
            molotov_trail_delay_ticks: 5,
            molotov_arc_max_ticks: 14,
            ammo_box_mags: 2,
            ammo_box_loose: 16,
            ammo_box_shells: 16,
            mag_hud_color_by_ammo_type: true,
            mag_tooltip_show_contents: true,
            plate_carrier_max_plates: 2,
            plate_hp_per_plate: 20,
            plate_base_absorb_fraction: 0.72,
            plate_ap_bypass_scale: 0.80,
            global_headshot_multiplier: 1.0,
            armor_penetration_scale: 1.0,
            enable_suppression_vignette: true,
            enable_damage_vignette: true,
            enable_kill_feed: true,
            kill_feed_show_mobs: true,
            kill_feed_duration_secs: 6.0,
            kill_feed_max_entries: 5,
            enable_custom_kill_messages: true,
            kill_feed_format_json: r#"[{"text":"{killer}","color":"aqua","bold":true},{"text":" [","color":"dark_gray"},{"text":"{weapon}","color":"gold"},{"text":"{modifiers}","color":"red"},{"text":"] ","color":"dark_gray"},{"text":"{victim}","color":"white"}]"#.to_string(),
            kf_show_headshot: true,
            kf_show_wallbang: true,
            kf_show_through_smoke: true,
            kf_show_flashed: true,
            kf_show_noscope: true,
            kf_show_explosive: true,
            kf_show_blaze: true,
        }
    }
}
