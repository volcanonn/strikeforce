//! Authoritative server-side physical ballistics (velocity, gravity drop, material penetration),
//! multi-pellet damage aggregation, headshot detection, target-block Redstone bullseye scoring,
//! sound effects, impact particles, and multiplayer-safe client/server state sync.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use glam::DVec3;
use mod_api::{
    ActiveEffect, BlockFace, BlockKey, BlockMetadata, BlockState, BlockUpdateFlags, ClipBlock,
    ClipFluid, EffectKey, EntityRef, EntityTypeKey, Hand, HostBlockStates, ItemKey, LevelRef,
    ParticleKey, ParticleOptions, PlayerRef, ServerHost, SoundSource, ToClient,
};

use crate::gameplay::ammo::{BulletType, decode_rounds_rle, encode_rounds_rle};
use crate::gameplay::kill_feed::{
    MOD_BLAZE, MOD_EXPLOSIVE, MOD_FLASHED, MOD_HEADSHOT, MOD_NOSCOPE, MOD_THROUGH_SMOKE,
    MOD_WALLBANG, emit_kill_event,
};
use crate::pack::GunpackRegistry;
use crate::pack::weapon::{AttachmentStats, GunId, ModSettings};

/// Bundled server particle, effect, settings, and armor keys used by physical ballistics & per-bullet ammo types.
#[derive(Clone, Default)]
pub struct BallisticFxKeys {
    pub smoke: Option<ParticleKey>,
    pub campfire_smoke: Option<ParticleKey>,
    pub flame: Option<ParticleKey>,
    pub crit: Option<ParticleKey>,
    pub block: Option<ParticleKey>,
    pub end_rod: Option<ParticleKey>,
    pub dragon_breath: Option<ParticleKey>,
    pub witch: Option<ParticleKey>,
    pub poison: Option<EffectKey>,
    pub slowness: Option<EffectKey>,
    pub weakness: Option<EffectKey>,
    pub wither: Option<EffectKey>,
    pub glowing: Option<EffectKey>,
    pub levitation: Option<EffectKey>,
    pub instant_damage: Option<EffectKey>,
    pub instant_health: Option<EffectKey>,
    pub vest_key: Option<ItemKey>,
    pub destructible_entities: &'static [EntityTypeKey],
    pub settings: ModSettings,
    pub kill_feed_chan: Option<&'static ToClient<Vec<u8>>>,
    pub vignette_chan: Option<&'static ToClient<Vec<u8>>>,
}

/// True when a bullet or blast is allowed to hit `ent`:
/// - All living entities (players, mobs, animals, villagers, armor stands) are always hittable.
/// - Non-living entities are strictly allowlisted to destructible vehicles/objects (minecarts, boats,
///   rafts, end crystals, paintings, item frames) — so XP orbs, dropped items, arrows, area clouds,
///   markers, and display entities are NEVER hit or killed!
#[inline]
fn is_hittable_entity(
    host: &dyn ServerHost,
    ent: EntityRef,
    destructible: &[EntityTypeKey],
) -> bool {
    if host.living(ent).is_some() {
        return true;
    }
    ent.kind(host)
        .is_some_and(|k| destructible.contains(&k))
}

struct TargetReset {
    level: LevelRef,
    pos: [i32; 3],
    ticks_left: u16,
}

/// A live physical projectile simulated on the server at 20 Hz with velocity, gravity drop,
/// air drag, distance falloff, and multi-material wall penetration.
#[derive(Clone, Debug)]
struct ActiveBullet {
    level: LevelRef,
    shooter_ent: EntityRef,
    shooter_uuid: Option<u128>,
    pos: DVec3,
    vel: DVec3,
    gravity_per_tick: f64,
    dist_traveled: f64,
    base_damage: f32,
    headshot_mult: f32,
    armor_ignore: f32,
    falloff_start: f32,
    falloff_end: f32,
    min_falloff_scale: f32,
    explosive_radius: f32,
    pen_power: f32,
    ticks_left: u16,
    bullet_type: BulletType,
    weapon_name: String,
    penetrated_blocks: u8,
    passed_smoke: bool,
    shooter_flashed: bool,
    noscope: bool,
}

static ACTIVE_TARGET_RESETS: OnceLock<Mutex<Vec<TargetReset>>> = OnceLock::new();
static ACTIVE_BULLETS: OnceLock<Mutex<Vec<ActiveBullet>>> = OnceLock::new();
static LAST_SHOT_TIME: OnceLock<Mutex<HashMap<u128, Instant>>> = OnceLock::new();
static TARGET_POWER_STATES: OnceLock<[Option<BlockState>; 16]> = OnceLock::new();
static SHOT_ENTROPY: AtomicU64 = AtomicU64::new(1);

fn target_power_state(host: &dyn ServerHost, power: i32) -> Option<BlockState> {
    let table = TARGET_POWER_STATES.get_or_init(|| {
        std::array::from_fn(|p| host.block_state_id(&format!("minecraft:target[power={p}]")))
    });
    table.get(power.clamp(0, 15) as usize).copied().flatten()
}

fn target_resets() -> &'static Mutex<Vec<TargetReset>> {
    ACTIVE_TARGET_RESETS.get_or_init(|| Mutex::new(Vec::new()))
}

fn active_bullets() -> &'static Mutex<Vec<ActiveBullet>> {
    ACTIVE_BULLETS.get_or_init(|| Mutex::new(Vec::new()))
}

fn last_shot_times() -> &'static Mutex<HashMap<u128, Instant>> {
    LAST_SHOT_TIME.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Vanilla Minecraft bullseye Redstone power (`1..=15`) for a hit on a `minecraft:target` block face.
fn target_bullseye_power(block: [i32; 3], face: BlockFace, location: [f64; 3]) -> i32 {
    let off = |v: f64, b: i32| ((v - b as f64) - 0.5).abs();
    let dx = off(location[0], block[0]);
    let dy = off(location[1], block[1]);
    let dz = off(location[2], block[2]);
    let distance = match face {
        BlockFace::Up | BlockFace::Down => dx.max(dz),
        BlockFace::North | BlockFace::South => dx.max(dy),
        BlockFace::East | BlockFace::West | _ => dy.max(dz),
    };
    ((15.0 * ((0.5 - distance) / 0.5).clamp(0.0, 1.0)).ceil() as i32).clamp(1, 15)
}

/// Schedule (or refresh) a `minecraft:target` block to reset back to `power=0` after 20 ticks (1.0 s),
/// matching vanilla arrow activation duration (dimension-safe across Nether/End/Overworld!).
fn schedule_target_reset(level: LevelRef, pos: [i32; 3]) {
    let mut list = target_resets().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = list.iter_mut().find(|r| r.level == level && r.pos == pos) {
        existing.ticks_left = 20;
    } else if list.len() < 128 {
        list.push(TargetReset {
            level,
            pos,
            ticks_left: 20,
        });
    }
}

/// Tick active shot `minecraft:target` blocks and reset their Redstone power to `0` once their pulse expires.
pub fn tick_target_blocks(host: &mut dyn ServerHost) {
    let expired: Vec<(LevelRef, [i32; 3])> = {
        let mut list = target_resets().lock().unwrap_or_else(|e| e.into_inner());
        if list.is_empty() {
            return;
        }
        let mut done = Vec::new();
        let mut i = 0;
        while i < list.len() {
            if list[i].ticks_left <= 1 {
                let entry = list.swap_remove(i);
                done.push((entry.level, entry.pos));
            } else {
                list[i].ticks_left -= 1;
                i += 1;
            }
        }
        done
    };
    if expired.is_empty() {
        return;
    }
    let Some(off_state) = target_power_state(host, 0) else {
        return;
    };
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    for (level, pos) in expired {
        if let Some(cur) = level.block_state(host, pos)
            && host
                .block_state_string(cur)
                .is_some_and(|s| s.starts_with("minecraft:target"))
            && cur != off_state
        {
            let _ = level.set_block(host, pos, off_state, flags);
        }
    }
}

/// Hit confirmation byte sent from Server -> Client to trigger HUD hitmarker + headshot ding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HitFeedback {
    None = 0,
    Body = 1,
    Headshot = 2,
}

impl HitFeedback {
    pub fn from_byte(b: u8) -> Self {
        match b {
            1 => Self::Body,
            2 => Self::Headshot,
            _ => Self::None,
        }
    }
}

/// Compact binary payload sent from client -> server on each shot (26 bytes).
#[derive(Clone, Copy, Debug)]
pub struct ShootPacket {
    pub gun_id: u32,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub spread_deg: f32,
    pub ads: bool,
    pub has_mag: bool,
    pub mag_rounds: u16,
    pub chambered: bool,
    pub falloff_range_scale: f32,
    pub flashed: bool,
}

impl ShootPacket {
    pub fn encode(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(26);
        out.extend_from_slice(&self.gun_id.to_le_bytes());
        out.extend_from_slice(&self.yaw_deg.to_le_bytes());
        out.extend_from_slice(&self.pitch_deg.to_le_bytes());
        out.extend_from_slice(&self.spread_deg.to_le_bytes());
        out.push(u8::from(self.ads) | (u8::from(self.flashed) << 1));
        out.extend_from_slice(&self.mag_rounds.to_le_bytes());
        out.push(if self.chambered { 1 } else { 0 });
        out.extend_from_slice(&self.falloff_range_scale.to_le_bytes());
        out.push(if self.has_mag { 1 } else { 0 });
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 25 {
            return None;
        }
        Some(Self {
            gun_id: u32::from_le_bytes(bytes[0..4].try_into().ok()?),
            yaw_deg: f32::from_le_bytes(bytes[4..8].try_into().ok()?),
            pitch_deg: f32::from_le_bytes(bytes[8..12].try_into().ok()?),
            spread_deg: f32::from_le_bytes(bytes[12..16].try_into().ok()?),
            ads: (bytes[16] & 1) != 0,
            flashed: (bytes[16] & 2) != 0,
            mag_rounds: u16::from_le_bytes(bytes[17..19].try_into().ok()?),
            chambered: bytes[19] != 0,
            falloff_range_scale: f32::from_le_bytes(bytes[20..24].try_into().ok()?),
            has_mag: bytes[24] != 0,
        })
    }
}

/// Client -> server tactical sync commands (Minecraft item cooldowns, Survival ammo, attachments).
#[derive(Clone, Debug)]
pub enum GunSyncPacket {
    ClearCooldown,
    SetCooldown {
        ticks: i32,
    },
    SaveGunState {
        gun_id: u32,
        /// Hotbar slot (`0..=8`) holding the gun (`0xFF` = active selected slot).
        hotbar_slot: u8,
        has_mag: bool,
        mag_rounds: u16,
        chambered: bool,
        jam: u8,
        attachments: Vec<String>,
    },
    ReloadCommit {
        gun_id: u32,
        /// Hotbar slot (`0..=8`) holding the gun (`0xFF` = active selected slot).
        hotbar_slot: u8,
        has_mag: bool,
        mag_rounds: u16,
        chambered: bool,
        consume_ammo: u16,
        /// `0` = none, `1` = load/swap physical mag, `2` = eject/unload mag into inventory,
        /// `3` = emergency speed drop-mag reload.
        mag_op: u8,
        had_old_mag: bool,
        old_mag_rounds: u16,
        mag_cap: u16,
    },
}

impl GunSyncPacket {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(34);
        match self {
            Self::ClearCooldown => out.push(0),
            Self::SetCooldown { ticks } => {
                out.push(1);
                out.extend_from_slice(&ticks.to_le_bytes());
            }
            Self::SaveGunState {
                gun_id,
                hotbar_slot,
                has_mag,
                mag_rounds,
                chambered,
                jam,
                attachments,
            } => {
                out.push(2);
                out.extend_from_slice(&gun_id.to_le_bytes());
                out.extend_from_slice(&mag_rounds.to_le_bytes());
                out.push(u8::from(*chambered) | (u8::from(*has_mag) << 1));
                out.push(*jam);
                out.push(*hotbar_slot);
                let joined = attachments.join(",");
                // UTF-8 safe truncation at <= 255 bytes so multi-byte characters are never split.
                let mut len = joined.len().min(255);
                while len > 0 && !joined.is_char_boundary(len) {
                    len -= 1;
                }
                out.push(len as u8);
                out.extend_from_slice(&joined.as_bytes()[..len]);
            }
            Self::ReloadCommit {
                gun_id,
                hotbar_slot,
                has_mag,
                mag_rounds,
                chambered,
                consume_ammo,
                mag_op,
                had_old_mag,
                old_mag_rounds,
                mag_cap,
            } => {
                out.push(3);
                out.extend_from_slice(&gun_id.to_le_bytes());
                out.extend_from_slice(&mag_rounds.to_le_bytes());
                out.push(u8::from(*chambered) | (u8::from(*has_mag) << 1));
                out.extend_from_slice(&consume_ammo.to_le_bytes());
                out.push((*mag_op & 0x0F) | (u8::from(*had_old_mag) << 4));
                out.extend_from_slice(&old_mag_rounds.to_le_bytes());
                out.extend_from_slice(&mag_cap.to_le_bytes());
                out.push(*hotbar_slot);
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let &tag = bytes.first()?;
        match tag {
            0 => Some(Self::ClearCooldown),
            1 if bytes.len() >= 5 => Some(Self::SetCooldown {
                ticks: i32::from_le_bytes(bytes[1..5].try_into().ok()?),
            }),
            2 if bytes.len() >= 11 => {
                let hotbar_slot = bytes[9];
                let len = bytes[10] as usize;
                let s = bytes
                    .get(11..11 + len)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");
                let attachments = s
                    .split(',')
                    .filter(|x| !x.is_empty())
                    .map(str::to_string)
                    .collect();
                Some(Self::SaveGunState {
                    gun_id: u32::from_le_bytes(bytes[1..5].try_into().ok()?),
                    hotbar_slot,
                    has_mag: (bytes[7] & 2) != 0,
                    mag_rounds: u16::from_le_bytes(bytes[5..7].try_into().ok()?),
                    chambered: (bytes[7] & 1) != 0,
                    jam: bytes[8],
                    attachments,
                })
            }
            3 if bytes.len() >= 16 => Some(Self::ReloadCommit {
                gun_id: u32::from_le_bytes(bytes[1..5].try_into().ok()?),
                hotbar_slot: bytes[15],
                has_mag: (bytes[7] & 2) != 0,
                mag_rounds: u16::from_le_bytes(bytes[5..7].try_into().ok()?),
                chambered: (bytes[7] & 1) != 0,
                consume_ammo: u16::from_le_bytes(bytes[8..10].try_into().ok()?),
                mag_op: bytes[10] & 0x0F,
                had_old_mag: (bytes[10] & 0x10) != 0,
                old_mag_rounds: u16::from_le_bytes(bytes[11..13].try_into().ok()?),
                mag_cap: u16::from_le_bytes(bytes[13..15].try_into().ok()?),
            }),
            _ => None,
        }
    }
}

/// Filter client-submitted attachment IDs against `gun.allowed_attachments` and per-slot exclusivity.
fn sanitize_attachments(
    reg: &GunpackRegistry,
    gun: &crate::pack::weapon::GunDef,
    raw: Vec<String>,
) -> Vec<String> {
    let mut seen_slots: HashSet<&str> = HashSet::new();
    let mut valid = Vec::with_capacity(raw.len());
    for id in raw {
        if !gun.allowed_attachments.iter().any(|a| a == &id) {
            continue;
        }
        let Some(def) = reg.attachments.get(&id) else {
            continue;
        };
        if seen_slots.insert(def.slot.as_str()) {
            valid.push(id);
        }
    }
    valid
}

/// Verify the player holds `gun.key` in `hotbar_slot` (or currently selected slot when `hotbar_slot >= 9`)
/// and return `(verified_slot, saved_state)`. Checking the explicit `hotbar_slot` prevents losing attachment
/// or reload saves when the player scrolls to another hotbar slot on the same tick!
fn verify_gun_in_slot(
    host: &dyn ServerHost,
    player: PlayerRef,
    gun: &crate::pack::weapon::GunDef,
    hotbar_slot: u8,
) -> Option<(usize, crate::gameplay::items::GunItemState)> {
    let slots = player.inventory_slots(host)?;
    if (hotbar_slot as usize) < 9
        && let Some((_, st)) = slots.iter().find(|(idx, _)| *idx == hotbar_slot as u32)
        && crate::gameplay::items::gun_key_from_stack(st).as_deref() == Some(gun.key.as_str())
    {
        return Some((
            hotbar_slot as usize,
            crate::gameplay::items::gun_state_from_stack(st),
        ));
    }
    let sel = player.selected_slot(host)?;
    let (_, st) = slots.iter().find(|(idx, _)| *idx as usize == sel)?;
    if crate::gameplay::items::gun_key_from_stack(st).as_deref() != Some(gun.key.as_str()) {
        return None;
    }
    Some((sel, crate::gameplay::items::gun_state_from_stack(st)))
}

/// Verify the player is actually holding `gun.key` in their main hand and return its saved `GunItemState`.
fn verify_held_gun(
    host: &dyn ServerHost,
    player: PlayerRef,
    gun: &crate::pack::weapon::GunDef,
) -> Option<crate::gameplay::items::GunItemState> {
    let stack = host
        .living(player.entity())
        .and_then(|l| l.hand_item(host, Hand::Main))?;
    if crate::gameplay::items::gun_key_from_stack(&stack).as_deref() != Some(gun.key.as_str()) {
        return None;
    }
    Some(crate::gameplay::items::gun_state_from_stack(&stack))
}

/// Apply a validated `GunSyncPacket` on the server: sets/clears Minecraft item cooldowns,
/// consumes real Survival inventory ammo/mags on reload, and persists validated gun state on the item.
pub fn handle_server_gun_sync(
    host: &mut dyn ServerHost,
    reg: &GunpackRegistry,
    player: PlayerRef,
    pkt: GunSyncPacket,
) {
    match pkt {
        GunSyncPacket::ClearCooldown => {
            let _ = player.remove_item_cooldown(host, "strikeforce:gun");
        }
        GunSyncPacket::SetCooldown { ticks } => {
            let clamped = ticks.clamp(0, 200);
            if clamped <= 0 {
                let _ = player.remove_item_cooldown(host, "strikeforce:gun");
            } else {
                let _ = player.set_item_cooldown(host, "strikeforce:gun", clamped);
            }
        }
        GunSyncPacket::SaveGunState {
            gun_id,
            hotbar_slot,
            has_mag,
            mag_rounds,
            chambered,
            jam,
            attachments,
        } => {
            if let Some(gun) = reg.gun(GunId(gun_id))
                && let Some((verified_slot, prev_state)) =
                    verify_gun_in_slot(host, player, gun, hotbar_slot)
            {
                let valid_atts = sanitize_attachments(reg, gun, attachments);
                let stats = AttachmentStats::compute(
                    valid_atts.iter().filter_map(|id| reg.attachments.get(id)),
                );
                let max_cap = stats
                    .effective_mag_capacity(gun.reload.mag_capacity)
                    .max(gun.reload.mag_capacity)
                    .max(1);
                let safe_rounds = if has_mag {
                    mag_rounds.min(max_cap)
                } else {
                    0
                };
                let next_chambered = chambered && gun.reload.supports_chamber_round;
                let prev_chambered = prev_state.chambered.unwrap_or(false);
                // When a pump-action, bolt-action, or tap-rack cycle chambers the next round from the tube/mag
                // (`!prev_chambered && next_chambered`), pop its exact `BulletType` from `mag_rle` into `chamber_btype`!
                let (next_rle, next_ch_bt) = if !prev_chambered && next_chambered {
                    let def_bt = BulletType::default_for_caliber(&gun.ammo_key);
                    let mut mag_vec = prev_state
                        .mag_rle
                        .as_deref()
                        .map(|s| decode_rounds_rle(s, max_cap))
                        .unwrap_or_default();
                    let prev_count = prev_state.mag_rounds.unwrap_or(0).min(max_cap) as usize;
                    while mag_vec.len() < prev_count {
                        mag_vec.push(def_bt);
                    }
                    mag_vec.truncate(prev_count);
                    let popped = mag_vec.pop().or(prev_state.chamber_btype).or(Some(def_bt));
                    mag_vec.truncate(safe_rounds as usize);
                    (Some(encode_rounds_rle(&mag_vec)), popped)
                } else if !next_chambered {
                    (None, None)
                } else {
                    (None, prev_state.chamber_btype)
                };
                crate::gameplay::items::update_gun_state_in_slot_typed(
                    host,
                    player,
                    gun,
                    Some(verified_slot),
                    false,
                    has_mag,
                    safe_rounds,
                    next_rle,
                    next_chambered,
                    next_ch_bt,
                    jam.min(3),
                    Some(valid_atts),
                );
            }
        }
        GunSyncPacket::ReloadCommit {
            gun_id,
            hotbar_slot,
            has_mag,
            mag_rounds,
            chambered,
            consume_ammo,
            mag_op,
            had_old_mag,
            old_mag_rounds,
            mag_cap,
        } => {
            let Some(gun) = reg.gun(GunId(gun_id)) else {
                return;
            };
            let Some((verified_slot, prev_state)) = verify_gun_in_slot(host, player, gun, hotbar_slot) else {
                return;
            };
            let stats = AttachmentStats::compute(
                prev_state
                    .attachments
                    .iter()
                    .filter_map(|id| reg.attachments.get(id)),
            );
            let eff_cap = stats
                .effective_mag_capacity(gun.reload.mag_capacity)
                .max(1);
            let is_creative = player.is_creative(host).unwrap_or(false);
            let mut commit_has_mag = has_mag;
            let mut commit_mag_rounds = mag_rounds.min(eff_cap);
            let mut commit_chambered = chambered && gun.reload.supports_chamber_round;
            let def_bt = BulletType::default_for_caliber(&gun.ammo_key);
            let commit_rle: Option<String>;
            let mut commit_ch_bt: Option<BulletType> = prev_state.chamber_btype;

            if !is_creative {
                // Server-authoritative old mag state prevents forging arbitrary ejected mags.
                let server_had_old = prev_state.has_mag.unwrap_or(had_old_mag);
                let server_old_rounds = prev_state
                    .mag_rounds
                    .unwrap_or(old_mag_rounds)
                    .min(eff_cap.max(gun.reload.mag_capacity));
                let server_old_cap = mag_cap
                    .clamp(1, eff_cap.max(gun.reload.mag_capacity).max(1));
                let server_old_rle = prev_state.mag_rle.clone().unwrap_or_else(|| {
                    encode_rounds_rle(&vec![def_bt; server_old_rounds as usize])
                });

                match mag_op {
                    1 | 3 => {
                        let drop_old = mag_op == 3;
                        let Some((loaded_rounds, loaded_rle)) =
                            crate::gameplay::items::swap_inventory_magazine(
                                host,
                                player,
                                gun,
                                server_had_old,
                                server_old_rounds,
                                &server_old_rle,
                                server_old_cap,
                                drop_old,
                            )
                        else {
                            // Player no longer has a matching magazine in inventory -> refuse reload!
                            return;
                        };
                        let mut mag_vec = decode_rounds_rle(&loaded_rle, eff_cap);
                        while mag_vec.len() < loaded_rounds.min(eff_cap) as usize {
                            mag_vec.push(def_bt);
                        }
                        mag_vec.truncate(eff_cap as usize);
                        let prev_ch = gun.reload.supports_chamber_round
                            && prev_state.chambered.unwrap_or(false);
                        commit_has_mag = true;
                        if gun.reload.supports_chamber_round && !prev_ch && !mag_vec.is_empty() {
                            commit_chambered = true;
                            commit_ch_bt = mag_vec.pop();
                        } else {
                            commit_chambered = prev_ch;
                        }
                        commit_mag_rounds = mag_vec.len() as u16;
                        commit_rle = Some(encode_rounds_rle(&mag_vec));
                    }
                    2 => {
                        if !server_had_old {
                            return;
                        }
                        crate::gameplay::items::eject_gun_magazine(
                            host,
                            player,
                            gun,
                            server_old_rounds,
                            &server_old_rle,
                            server_old_cap,
                        );
                        commit_has_mag = false;
                        commit_mag_rounds = 0;
                        commit_rle = Some(String::new());
                        commit_chambered = gun.reload.supports_chamber_round
                            && prev_state.chambered.unwrap_or(chambered);
                    }
                    _ if consume_ammo > 0 => {
                        // Enforce strict tube + chamber room BEFORE consuming any loose ammo (prevents infinite reload!).
                        let prev_ch = gun.reload.supports_chamber_round
                            && prev_state.chambered.unwrap_or(false);
                        let need_ch = u16::from(gun.reload.supports_chamber_round && !prev_ch);
                        let room_tube = eff_cap.saturating_sub(server_old_rounds);
                        let max_add = room_tube.saturating_add(need_ch);
                        let req = consume_ammo.min(max_add);
                        if req == 0 {
                            return;
                        }
                        let taken_vec = crate::gameplay::items::consume_inventory_ammo_typed(
                            host,
                            player,
                            &gun.ammo_key,
                            req,
                            false,
                        );
                        if taken_vec.is_empty() {
                            return;
                        }
                        let mut tube = decode_rounds_rle(&server_old_rle, eff_cap);
                        while tube.len() < server_old_rounds.min(eff_cap) as usize {
                            tube.push(def_bt);
                        }
                        tube.truncate(eff_cap as usize);
                        let mut new_ch = prev_ch;
                        let mut iter = taken_vec.into_iter();
                        if gun.reload.supports_chamber_round
                            && !new_ch
                            && let Some(first_bt) = iter.next()
                        {
                            new_ch = true;
                            commit_ch_bt = Some(first_bt);
                        }
                        for bt in iter {
                            if tube.len() < eff_cap as usize {
                                tube.push(bt);
                            }
                        }
                        commit_has_mag = true;
                        commit_chambered = new_ch;
                        commit_mag_rounds = tube.len() as u16;
                        commit_rle = Some(encode_rounds_rle(&tube));
                    }
                    _ => return,
                }
            } else {
                // In Creative, if the player has a special loose ammo type in inventory, reload that type!
                if !gun.reload.supports_chamber_round {
                    commit_chambered = false;
                    commit_ch_bt = None;
                }
                if commit_has_mag {
                    let chosen = crate::gameplay::items::consume_inventory_ammo_typed(
                        host,
                        player,
                        &gun.ammo_key,
                        1,
                        true,
                    )
                    .first()
                    .copied()
                    .unwrap_or(def_bt);
                    commit_rle = Some(encode_rounds_rle(&vec![chosen; commit_mag_rounds as usize]));
                    if commit_chambered {
                        commit_ch_bt = Some(chosen);
                    }
                } else {
                    commit_rle = Some(String::new());
                }
            }
            crate::gameplay::items::update_gun_state_in_slot_typed(
                host,
                player,
                gun,
                Some(verified_slot),
                false,
                commit_has_mag,
                commit_mag_rounds,
                commit_rle,
                commit_chambered,
                commit_ch_bt,
                0,
                None,
            );
        }
    }
}

/// Compact binary payload for server-side sound cues (reload, dry-click, jam clear).
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum SoundCueKind {
    DryClick = 0,
    ReloadTactical = 1,
    ReloadEmpty = 2,
    ClearJam = 3,
}

impl SoundCueKind {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::DryClick),
            1 => Some(Self::ReloadTactical),
            2 => Some(Self::ReloadEmpty),
            3 => Some(Self::ClearJam),
            _ => None,
        }
    }
}

/// Validate a player's shot on the server, spawn physical bullets with real velocity, gravity drop,
/// and material penetration, and step them 1 tick immediately so close-quarters hits feel instant!
#[allow(clippy::too_many_arguments)]
pub fn handle_server_shot(
    host: &mut dyn ServerHost,
    reg: &GunpackRegistry,
    shooter: PlayerRef,
    pkt: ShootPacket,
    fx: BallisticFxKeys,
    hit_feedback_chan: Option<&ToClient<Vec<u8>>>,
) {
    let Some(gun) = reg.gun(GunId(pkt.gun_id)) else {
        return;
    };
    let Some(prev_state) = verify_held_gun(host, shooter, gun) else {
        return;
    };
    let shooter_ent = shooter.entity();
    let Some(level) = shooter_ent.level(host) else {
        return;
    };
    let Some(eye) = shooter_ent.eye_position(host) else {
        return;
    };
    let shooter_uuid = shooter_ent.uuid(host);
    let is_creative = shooter.is_creative(host).unwrap_or(false);

    // Server-side multiplayer validation: refuse jammed shots, 0-ammo survival shots, and RPM exploits.
    if prev_state.jam != 0 {
        return;
    }
    if !is_creative {
        let had_round = prev_state.chambered.unwrap_or(true)
            || prev_state.mag_rounds.unwrap_or(1) > 0;
        if !had_round {
            return;
        }
    }
    if let Some(uuid) = shooter_uuid {
        let min_interval_secs = ((60.0 / gun.fire.rpm.max(30.0)) * 0.72).max(0.025);
        let now = Instant::now();
        let mut map = last_shot_times().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&prev) = map.get(&uuid)
            && now.duration_since(prev).as_secs_f32() < min_interval_secs
        {
            return;
        }
        map.insert(uuid, now);
        if map.len() > 256 {
            map.retain(|_, t| now.duration_since(*t).as_secs() < 60);
        }
    }

    // 1. Persist validated Rounds Fired & ammo state on the held gun item.
    let stats = AttachmentStats::compute(
        prev_state
            .attachments
            .iter()
            .filter_map(|id| reg.attachments.get(id)),
    );
    let max_cap = stats
        .effective_mag_capacity(gun.reload.mag_capacity)
        .max(gun.reload.mag_capacity)
        .max(1);
    let def_bt = BulletType::default_for_caliber(&gun.ammo_key);
    let mut mag_vec = prev_state
        .mag_rle
        .as_deref()
        .map(|s| decode_rounds_rle(s, max_cap))
        .unwrap_or_default();
    let prev_count = prev_state.mag_rounds.unwrap_or(0).min(max_cap) as usize;
    while mag_vec.len() < prev_count {
        mag_vec.push(def_bt);
    }
    mag_vec.truncate(prev_count);

    // Pop the EXACT per-bullet `BulletType` fired (LIFO: chamber first, then top of magazine!).
    let fired_bt: BulletType = if is_creative {
        prev_state
            .chamber_btype
            .or_else(|| mag_vec.last().copied())
            .unwrap_or(def_bt)
    } else if gun.reload.supports_chamber_round {
        let bt = prev_state
            .chamber_btype
            .or_else(|| mag_vec.last().copied())
            .unwrap_or(def_bt);
        bt
    } else {
        mag_vec.pop().unwrap_or(def_bt)
    };
    let next_ch_bt = if is_creative {
        if pkt.chambered { Some(fired_bt) } else { None }
    } else if gun.reload.supports_chamber_round {
        if pkt.chambered {
            mag_vec.pop().or(Some(def_bt))
        } else {
            None
        }
    } else {
        None
    };
    let next_mag_rounds = if pkt.has_mag {
        pkt.mag_rounds.min(max_cap)
    } else {
        0
    };
    if !is_creative {
        while mag_vec.len() > next_mag_rounds as usize {
            mag_vec.pop();
        }
    }
    let next_rle = encode_rounds_rle(&mag_vec);

    crate::gameplay::items::update_held_gun_state_typed(
        host,
        shooter,
        gun,
        true,
        pkt.has_mag,
        next_mag_rounds,
        Some(next_rle),
        pkt.chambered,
        next_ch_bt,
        0,
        None,
    );

    // 2. Spawn physical bullets with conical spread, muzzle velocity, gravity drop, and penetration!
    let yaw = if pkt.yaw_deg.is_finite() {
        pkt.yaw_deg
    } else {
        0.0
    };
    let pitch = if pkt.pitch_deg.is_finite() {
        pkt.pitch_deg.clamp(-89.9, 89.9)
    } else {
        0.0
    };
    let bmod = fired_bt.modifiers();
    let spread_deg = (if pkt.spread_deg.is_finite() {
        pkt.spread_deg
            .clamp((gun.fire.ads_spread * 0.25).min(0.1), 25.0)
    } else {
        gun.fire.hipfire_spread
    }) * bmod.spread_scale;
    let range_mul = if pkt.falloff_range_scale.is_finite() {
        pkt.falloff_range_scale.clamp(0.5, 2.0)
    } else {
        1.0
    };

    let base_dir = look_dir(yaw, pitch);
    let up_ref = if base_dir.y.abs() > 0.96 {
        DVec3::X
    } else {
        DVec3::Y
    };
    let basis_right = base_dir.cross(up_ref).normalize_or_zero();
    let basis_up = basis_right.cross(base_dir).normalize_or_zero();

    let is_rocket = gun.ballistics.explosive_radius > 0.1;
    let speed = if is_rocket {
        // Real visible flying RPG-7 rocket speed (~48 m/s = 2.4 blocks/tick) so you can see the 3D warhead + smoke plume!
        2.4_f64
    } else {
        ((gun.ballistics.speed as f64) * bmod.speed_scale).clamp(4.5, 30.0)
    };
    // Realistic velocity-scaled drop: snipers fly flatter (~0.018 b/t²), pistols/shotguns drop more, subsonic drops steeper!
    let gravity_per_tick = if is_rocket {
        0.010
    } else {
        ((16.0 / speed).clamp(0.60, 1.45)) * 0.028 * bmod.gravity_scale
    };
    let life_ticks = if is_rocket {
        80
    } else {
        (gun.ballistics.life_ticks).clamp(16, 60)
    };
    let pellets = if bmod.force_single_pellet {
        1
    } else {
        gun.ballistics.pellets.max(1)
    };
    let pellet_dmg = (gun.ballistics.damage * bmod.damage_scale) / pellets as f32;
    let eff_armor_ignore = ((gun.ballistics.armor_ignore + bmod.armor_ignore_add)
        * fx.settings.armor_penetration_scale)
        .clamp(0.0, 1.0);
    let eff_headshot_mult = (gun.ballistics.headshot_multiplier
        * fx.settings.global_headshot_multiplier)
        .max(0.1);
    let pen_power = (if pellets > 1 {
        // Buckshot pellets easily shatter glass & foliage, but don't punch through solid walls.
        0.52 + eff_armor_ignore * 0.35
    } else {
        0.55 + eff_armor_ignore * 1.45 + (gun.ballistics.damage / 18.0).min(1.25)
    } + bmod.pen_power_add)
        .max(0.15);

    // Blaze incendiary muzzle fire blast (dramatic fiery flame + smoke cone right out of the barrel!).
    if fired_bt == BulletType::Blaze {
        let muzzle_pt = DVec3::new(eye[0], eye[1] - 0.10, eye[2]) + base_dir * 0.85;
        let is_shotgun = pellets > 1 || gun.category == "shotgun";
        let steps = if is_shotgun { 5 } else { 3 };
        if let Some(fk) = fx.flame {
            let p = ParticleOptions::simple(fk);
            for s in 0..steps {
                let d = 0.55 + (s as f64) * 0.65;
                let pt = muzzle_pt + base_dir * d;
                let spread = (0.08 + (s as f64) * 0.09) * if is_shotgun { 1.4 } else { 0.85 };
                let count = if is_shotgun { 5 } else { 2 };
                level.send_particles(
                    host,
                    &p,
                    None,
                    [pt.x, pt.y, pt.z],
                    [spread, spread * 0.8, spread],
                    0.06,
                    count,
                );
            }
        }
        if let Some(sk) = fx.smoke {
            let p = ParticleOptions::simple(sk);
            let pt = muzzle_pt + base_dir * 1.1;
            level.send_particles(
                host,
                &p,
                None,
                [pt.x, pt.y, pt.z],
                [0.18, 0.16, 0.18],
                0.04,
                if is_shotgun { 8 } else { 3 },
            );
        }
    }

    let weapon_name = crate::gameplay::items::format_gun_name(gun);
    let noscope = gun.category == "sniper" && !pkt.ads;

    let seq = SHOT_ENTROPY.fetch_add(1, Ordering::Relaxed);
    let mut seed: u64 = (pkt.gun_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ seq.wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ ((yaw.to_bits() as u64) << 32)
        ^ (pitch.to_bits() as u64);

    let mut next_u01 = || -> f64 {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        let out = seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((out >> 11) as f64) / ((1u64 << 53) as f64)
    };

    let max_rad = (spread_deg as f64 * 0.5).to_radians();
    let start_pos = if is_rocket {
        DVec3::new(eye[0], eye[1] - 0.08, eye[2]) + base_dir * 0.65
    } else {
        DVec3::new(eye[0], eye[1], eye[2])
    };
    let mut batch = Vec::with_capacity(pellets as usize);
    for _ in 0..pellets {
        // True uniform-disk conical dispersion (no square corners, no pitch singularity!).
        let r = next_u01().sqrt() * max_rad;
        let theta = next_u01() * std::f64::consts::TAU;
        let dir = (base_dir
            + basis_right * (r.tan() * theta.cos())
            + basis_up * (r.tan() * theta.sin()))
        .normalize();
        batch.push(ActiveBullet {
            level,
            shooter_ent,
            shooter_uuid,
            pos: start_pos,
            vel: dir * speed,
            gravity_per_tick,
            dist_traveled: 0.0,
            base_damage: pellet_dmg,
            headshot_mult: eff_headshot_mult,
            armor_ignore: eff_armor_ignore,
            falloff_start: gun.ballistics.falloff_start * range_mul,
            falloff_end: gun.ballistics.falloff_end * range_mul,
            min_falloff_scale: gun.ballistics.min_falloff_scale,
            explosive_radius: gun.ballistics.explosive_radius,
            pen_power,
            ticks_left: life_ticks,
            bullet_type: fired_bt,
            weapon_name: weapon_name.clone(),
            penetrated_blocks: 0,
            passed_smoke: false,
            shooter_flashed: pkt.flashed,
            noscope,
        });
    }

    // Step tick #1 immediately so close-quarters shots (<16 blocks) feel crisp and zero-latency,
    // then enqueue surviving bullets for multi-tick flight with gravity drop & penetration!
    let survivors = step_bullet_batch(host, batch, fx, hit_feedback_chan);
    if !survivors.is_empty() {
        let mut pool = active_bullets().lock().unwrap_or_else(|e| e.into_inner());
        let room = 256usize.saturating_sub(pool.len());
        pool.extend(survivors.into_iter().take(room));
    }
}

/// Snapshot active in-flight RPG / explosive rockets `(level, world_pos, [pitch_rad, yaw_rad, roll_rad])`
/// so `world_fx` broadcasts them alongside thrown grenades for 3D rendering in `world_drawn.rs`.
pub fn snapshot_active_rockets() -> Vec<(LevelRef, [f64; 3], [f32; 3])> {
    let pool = active_bullets().lock().unwrap_or_else(|e| e.into_inner());
    pool.iter()
        .filter(|b| b.explosive_radius > 0.1)
        .map(|b| {
            let v = b.vel;
            let yaw = (-v.x).atan2(-v.z) as f32;
            let horiz = (v.x * v.x + v.z * v.z).sqrt().max(1e-5);
            let pitch = v.y.atan2(horiz) as f32;
            let roll = (b.dist_traveled as f32) * 0.35;
            (b.level, [b.pos.x, b.pos.y, b.pos.z], [pitch, yaw, roll])
        })
        .collect()
}

/// Step all in-flight physical bullets one server tick (20 Hz): gravity drop, air drag,
/// material penetration, multi-pellet damage aggregation, and hit feedback!
pub fn tick_bullets(
    host: &mut dyn ServerHost,
    fx: BallisticFxKeys,
    hit_feedback_chan: Option<&ToClient<Vec<u8>>>,
) {
    let batch = {
        let mut pool = active_bullets().lock().unwrap_or_else(|e| e.into_inner());
        if pool.is_empty() {
            return;
        }
        std::mem::take(&mut *pool)
    };
    let survivors = step_bullet_batch(host, batch, fx, hit_feedback_chan);
    if !survivors.is_empty() {
        let mut pool = active_bullets().lock().unwrap_or_else(|e| e.into_inner());
        let room = 256usize.saturating_sub(pool.len());
        pool.extend(survivors.into_iter().take(room));
    }
}

/// Aggregated damage entry so multiple shotgun pellets striking the same target in one tick
/// deal ONE combined `hurt()` call (preventing vanilla invulnerability frames from eating pellets 2..N!).
struct AggregatedHit {
    level: LevelRef,
    entity: EntityRef,
    entity_uuid: Option<u128>,
    shooter_ent: EntityRef,
    shooter_uuid: Option<u128>,
    total_damage: f32,
    headshot: bool,
    armor_ignore: f32,
    last_loc: [f64; 3],
    bullet_type: BulletType,
    weapon_name: String,
    modifiers: u8,
}

fn step_bullet_batch(
    host: &mut dyn ServerHost,
    bullets: Vec<ActiveBullet>,
    fx: BallisticFxKeys,
    hit_feedback_chan: Option<&ToClient<Vec<u8>>>,
) -> Vec<ActiveBullet> {
    let smoke_key = fx.smoke;
    let campfire_smoke_key = fx.campfire_smoke;
    let flame_key = fx.flame;
    let crit_key = fx.crit;
    let block_key = fx.block;
    let mut survivors = Vec::with_capacity(bullets.len());
    let mut entity_hits: Vec<AggregatedHit> = Vec::new();
    let mut target_hits: Vec<(LevelRef, [i32; 3], i32, [f64; 3])> = Vec::new();
    let mut suppressed_players: HashSet<u128> = HashSet::new();
    let mut block_sound_budget: u8 = 4;
    let online_players: Vec<(PlayerRef, Option<u128>, LevelRef, DVec3)> =
        if fx.settings.enable_suppression_vignette && fx.vignette_chan.is_some() {
            host.players()
                .server_players()
                .into_iter()
                .filter_map(|p| {
                    let e = p.entity();
                    let lv = e.level(host)?;
                    let eye = e.eye_position(host)?;
                    Some((p, e.uuid(host), lv, DVec3::new(eye[0], eye[1], eye[2])))
                })
                .collect()
        } else {
            Vec::new()
        };

    for mut b in bullets {
        if b.ticks_left == 0 {
            continue;
        }
        b.ticks_left -= 1;

        // Subtle air drag + gravity drop along this tick's ballistic arc.
        b.vel.y -= b.gravity_per_tick;
        b.vel *= 0.992;

        let mut seg_start = b.pos;
        let seg_end = b.pos + b.vel;
        let mut alive = true;
        // Allow up to 3 wall/glass penetrations within a single tick's travel segment!
        for _pen_step in 0..3 {
            let seg_vec = seg_end - seg_start;
            let seg_len = seg_vec.length();
            if seg_len < 1e-4 {
                break;
            }
            let seg_dir = seg_vec / seg_len;
            let start_arr = [seg_start.x, seg_start.y, seg_start.z];
            let end_arr = [seg_end.x, seg_end.y, seg_end.z];

            let block_hit = b
                .level
                .clip(host, start_arr, end_arr, ClipBlock::Collider, ClipFluid::None)
                .filter(|h| !h.miss);

            let (ray_end, block_dist) = if let Some(bh) = block_hit {
                let d = DVec3::new(
                    bh.location[0] - seg_start.x,
                    bh.location[1] - seg_start.y,
                    bh.location[2] - seg_start.z,
                )
                .length();
                (bh.location, d)
            } else {
                (end_arr, seg_len)
            };

            if !b.passed_smoke
                && crate::gameplay::gear::is_ray_through_smoke(b.level, start_arr, ray_end)
            {
                b.passed_smoke = true;
            }

            // Suppression near-miss detection: if an enemy bullet zips within 4.0 blocks of another player,
            // trigger a subtle suppression vignette pulse!
            if !online_players.is_empty() {
                let ra = seg_start;
                let rb = DVec3::new(ray_end[0], ray_end[1], ray_end[2]);
                let rab = rb - ra;
                let rab_len2 = rab.length_squared();
                for &(_p, puuid, plevel, peye) in &online_players {
                    if plevel != b.level || puuid == b.shooter_uuid {
                        continue;
                    }
                    if let Some(u) = puuid
                        && !suppressed_players.contains(&u)
                    {
                        let t = if rab_len2 > 1e-6 {
                            ((peye - ra).dot(rab) / rab_len2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let closest = ra + rab * t;
                        if closest.distance_squared(peye) <= 16.0 {
                            suppressed_players.insert(u);
                        }
                    }
                }
            }

            // Check hittable entities strictly BEFORE the struck block (no hitting through walls,
            // and never hitting XP orbs, dropped items, arrows, or non-killable utility entities!).
            let closest_ent = b
                .level
                .ray_trace_entities(host, start_arr, ray_end, 0.12, Some(b.shooter_ent))
                .and_then(|hits| {
                    hits.into_iter()
                        .filter(|h| {
                            h.distance <= block_dist
                                && is_hittable_entity(host, h.entity, fx.destructible_entities)
                        })
                        .min_by(|a, b| a.distance.total_cmp(&b.distance))
                });

            if let Some(hit) = closest_ent {
                if b.explosive_radius > 0.1 {
                    detonate_explosive_warhead(
                        host,
                        b.level,
                        b.shooter_ent,
                        b.shooter_uuid,
                        hit.location,
                        b.explosive_radius as f64,
                        b.base_damage,
                        &b.weapon_name,
                        &fx,
                        hit_feedback_chan,
                    );
                    alive = false;
                    break;
                }
                let total_dist = (b.dist_traveled + hit.distance) as f32;
                let falloff = if total_dist <= b.falloff_start {
                    1.0
                } else if total_dist >= b.falloff_end {
                    b.min_falloff_scale
                } else {
                    let t = (total_dist - b.falloff_start) / (b.falloff_end - b.falloff_start).max(1.0);
                    1.0 + (b.min_falloff_scale - 1.0) * t
                };
                let is_headshot = hit.entity.bounding_box(host).is_some_and(|[min, max]| {
                    let h = (max[1] - min[1]).max(0.1);
                    hit.location[1] >= min[1] + h * 0.75
                });
                let mut dmg = b.base_damage * falloff;
                if is_headshot {
                    dmg *= b.headshot_mult;
                }
                let mut mods = 0u8;
                if is_headshot {
                    mods |= MOD_HEADSHOT;
                }
                if b.penetrated_blocks > 0 {
                    mods |= MOD_WALLBANG;
                }
                if b.passed_smoke {
                    mods |= MOD_THROUGH_SMOKE;
                }
                if b.shooter_flashed {
                    mods |= MOD_FLASHED;
                }
                if b.noscope {
                    mods |= MOD_NOSCOPE;
                }
                if b.bullet_type == BulletType::Blaze {
                    mods |= MOD_BLAZE;
                }

                let ent_uuid = hit.entity.uuid(host);
                if let Some(existing) = entity_hits.iter_mut().find(|eh| {
                    eh.shooter_uuid == b.shooter_uuid
                        && ent_uuid.is_some()
                        && eh.entity_uuid == ent_uuid
                }) {
                    existing.total_damage += dmg;
                    existing.headshot |= is_headshot;
                    existing.armor_ignore = existing.armor_ignore.max(b.armor_ignore);
                    existing.last_loc = hit.location;
                    existing.modifiers |= mods;
                } else {
                    entity_hits.push(AggregatedHit {
                        level: b.level,
                        entity: hit.entity,
                        entity_uuid: ent_uuid,
                        shooter_ent: b.shooter_ent,
                        shooter_uuid: b.shooter_uuid,
                        total_damage: dmg,
                        headshot: is_headshot,
                        armor_ignore: b.armor_ignore,
                        last_loc: hit.location,
                        bullet_type: b.bullet_type,
                        weapon_name: b.weapon_name.clone(),
                        modifiers: mods,
                    });
                }
                alive = false;
                break;
            }

            if let Some(bh) = block_hit {
                if b.explosive_radius > 0.1 {
                    let blast_at = [
                        bh.location[0] - seg_dir.x * 0.20,
                        bh.location[1] - seg_dir.y * 0.20,
                        bh.location[2] - seg_dir.z * 0.20,
                    ];
                    detonate_explosive_warhead(
                        host,
                        b.level,
                        b.shooter_ent,
                        b.shooter_uuid,
                        blast_at,
                        b.explosive_radius as f64,
                        b.base_damage,
                        &b.weapon_name,
                        &fx,
                        hit_feedback_chan,
                    );
                    alive = false;
                    break;
                }
                // Capture block key, block state & block name BEFORE any glass destruction so tags & particles always match!
                let hit_state_opt = b.level.block_state(host, bh.block);
                let hit_block_key = b.level.block(host, bh.block);
                let block_id_str = hit_block_key
                    .and_then(|bkey| host.block_states().name(bkey).ok().map(str::to_string));
                let block_id_ref = block_id_str.as_deref().unwrap_or("");
                let sound_type = hit_state_opt.and_then(|st| host.block_states().sound(st));
                let is_flammable = hit_block_key
                    .is_some_and(|bk| crate::gameplay::gear::is_block_flammable(host, bk));

                // Target block bullseye Redstone activation!
                if block_id_ref == "minecraft:target"
                    || hit_state_opt.is_some_and(|st| {
                        host.block_state_string(st)
                            .is_some_and(|s| s.starts_with("minecraft:target"))
                    })
                {
                    let power = target_bullseye_power(bh.block, bh.face, bh.location);
                    if let Some(existing) = target_hits
                        .iter_mut()
                        .find(|(lv, p, _, _)| *lv == b.level && *p == bh.block)
                    {
                        if power > existing.2 {
                            existing.2 = power;
                            existing.3 = bh.location;
                        }
                    } else {
                        target_hits.push((b.level, bh.block, power, bh.location));
                    }
                }

                let is_glass = is_shatterable_block(host, hit_block_key, block_id_ref);
                if is_glass {
                    let _ = b.level.destroy_block(host, bh.block, false, None, false);
                    if block_sound_budget > 0 {
                        if let Some(st) = &sound_type {
                            b.level.play_sound(
                                host,
                                &st.break_sound,
                                bh.location,
                                SoundSource::Blocks,
                                0.85,
                                1.05,
                            );
                        }
                        block_sound_budget -= 1;
                    }
                } else if block_sound_budget > 0 {
                    if let Some(st) = &sound_type {
                        b.level.play_sound(
                            host,
                            &st.hit,
                            bh.location,
                            SoundSource::Blocks,
                            0.65,
                            st.pitch * 1.25,
                        );
                    } else {
                        b.level.play_sound(
                            host,
                            "minecraft:block.stone.hit",
                            bh.location,
                            SoundSource::Blocks,
                            0.60,
                            1.4,
                        );
                    }
                    block_sound_budget -= 1;
                }

                // Spawn real block-break particles (captured BEFORE glass destruction!) + crisp impact sparks.
                let hit_pos = [
                    bh.location[0] - seg_dir.x * 0.08,
                    bh.location[1] - seg_dir.y * 0.08,
                    bh.location[2] - seg_dir.z * 0.08,
                ];
                if let Some(bk) = block_key
                    && let Some(hit_state) = hit_state_opt
                {
                    let (sprite, tint) = if !block_id_ref.is_empty() {
                        block_particle_sprite(block_id_ref)
                    } else {
                        ("block/stone".to_string(), 0xFFFFFF)
                    };
                    let bpart = ParticleOptions::block(bk, sprite, tint);
                    b.level.send_particles(
                        host,
                        &bpart,
                        Some(hit_state),
                        hit_pos,
                        [0.12, 0.12, 0.12],
                        0.16,
                        if is_glass { 14 } else { 8 },
                    );
                }
                if let Some(ck) = crit_key {
                    let spark = ParticleOptions::simple(ck);
                    b.level
                        .send_particles(host, &spark, None, hit_pos, [0.06, 0.06, 0.06], 0.09, 3);
                }

                // Blaze incendiary rounds ignite `#strikeforce:flammable` blocks (leaves, wood, wool, hay, etc.)
                // IMMEDIATELY on contact — even when pellets punch straight through a leaf canopy!
                if b.bullet_type == BulletType::Blaze && is_flammable {
                    crate::gameplay::gear::try_ignite_face(host, b.level, bh.block, bh.face, true);
                    if let Some(fk) = flame_key {
                        let p = ParticleOptions::simple(fk);
                        b.level.send_particles(
                            host,
                            &p,
                            None,
                            hit_pos,
                            [0.18, 0.18, 0.18],
                            0.06,
                            5,
                        );
                    }
                }

                // Material penetration: glass shatters with minimal loss; foliage/wood/thin walls pierce by caliber!
                if is_glass {
                    b.pen_power -= 0.15;
                    b.base_damage *= 0.94;
                    b.dist_traveled += block_dist + 0.12;
                    seg_start = DVec3::new(bh.location[0], bh.location[1], bh.location[2])
                        + seg_dir * 0.12;
                    if b.pen_power <= 0.05 || b.base_damage < 0.5 {
                        alive = false;
                        break;
                    }
                    continue;
                }
                if let Some((pen_cost, dmg_retain)) =
                    material_penetration_cost(host, hit_block_key, block_id_ref)
                    && b.pen_power >= pen_cost
                {
                    b.pen_power -= pen_cost;
                    b.base_damage *= dmg_retain;
                    b.vel *= 0.80;
                    b.penetrated_blocks = b.penetrated_blocks.saturating_add(1);
                    // Step cleanly across the penetrated block so the next ray exits the far side!
                    let step_through = 1.08_f64;
                    let exit_pt = DVec3::new(bh.location[0], bh.location[1], bh.location[2])
                        + seg_dir * step_through;
                    b.dist_traveled += block_dist + step_through;
                    if let Some(ck) = crit_key {
                        let spark = ParticleOptions::simple(ck);
                        b.level.send_particles(
                            host,
                            &spark,
                            None,
                            [exit_pt.x, exit_pt.y, exit_pt.z],
                            [0.08, 0.08, 0.08],
                            0.10,
                            3,
                        );
                    }
                    seg_start = exit_pt;
                    if b.pen_power <= 0.05 || b.base_damage < 0.5 {
                        alive = false;
                        break;
                    }
                    continue;
                }

                // Special round block-impact effects (Blaze ignites impact spot; Dragon's Breath spawns purple acid cloud!)
                if b.bullet_type == BulletType::Blaze {
                    if !is_flammable {
                        crate::gameplay::gear::try_ignite_face(host, b.level, bh.block, bh.face, false);
                    }
                    if let Some(fk) = flame_key {
                        let p = ParticleOptions::simple(fk);
                        b.level.send_particles(host, &p, None, hit_pos, [0.15, 0.15, 0.15], 0.06, 6);
                    }
                } else if b.bullet_type == BulletType::DragonsBreath {
                    crate::gameplay::gear::spawn_dragons_breath_cloud(b.level, b.shooter_ent, bh.location);
                    if let Some(dk) = fx.dragon_breath {
                        let p = ParticleOptions::simple(dk);
                        b.level.send_particles(host, &p, None, bh.location, [0.3, 0.2, 0.3], 0.04, 10);
                    }
                }

                // Stopped by solid impenetrable wall!
                alive = false;
                break;
            } else {
                // Clean flight for the rest of this tick!
                b.dist_traveled += seg_len;
                b.pos = seg_end;
                break;
            }
        }

        if alive && b.ticks_left > 0 && b.vel.length_squared() > 0.25 && b.dist_traveled < 260.0 {
            // Emit fiery rocket exhaust & billowing smoke trail out the back of flying RPG-7 warheads!
            if b.explosive_radius > 0.1 {
                let dir = b.vel.normalize_or_zero();
                let tail = b.pos - dir * 0.72;
                let tail_arr = [tail.x, tail.y, tail.z];
                if let Some(fk) = flame_key {
                    let p = ParticleOptions::simple(fk);
                    b.level.send_particles(host, &p, None, tail_arr, [0.06, 0.06, 0.06], 0.03, 3);
                }
                if let Some(sk) = campfire_smoke_key.or(smoke_key) {
                    let p = ParticleOptions::simple(sk);
                    b.level.send_particles(host, &p, None, tail_arr, [0.10, 0.10, 0.10], 0.015, 2);
                }
            } else {
                // Per-bullet flight trails: Tracer, Blaze, Dragon's Breath, and configurable Subsonic wisp!
                let pt = [b.pos.x, b.pos.y, b.pos.z];
                let mid = [
                    b.pos.x - b.vel.x * 0.5,
                    b.pos.y - b.vel.y * 0.5,
                    b.pos.z - b.vel.z * 0.5,
                ];
                match b.bullet_type {
                    BulletType::Tracer => {
                        if let Some(ek) = fx.end_rod.or(flame_key) {
                            let p = ParticleOptions::simple(ek);
                            b.level.send_particles(host, &p, None, mid, [0.01, 0.01, 0.01], 0.0, 1);
                            b.level.send_particles(host, &p, None, pt, [0.01, 0.01, 0.01], 0.0, 1);
                        }
                    }
                    BulletType::Blaze => {
                        if let Some(fk) = flame_key {
                            let p = ParticleOptions::simple(fk);
                            b.level.send_particles(host, &p, None, mid, [0.04, 0.04, 0.04], 0.02, 2);
                            b.level.send_particles(host, &p, None, pt, [0.04, 0.04, 0.04], 0.02, 2);
                        }
                    }
                    BulletType::DragonsBreath => {
                        if let Some(dk) = fx.dragon_breath {
                            let p = ParticleOptions::simple(dk);
                            b.level.send_particles(host, &p, None, mid, [0.05, 0.05, 0.05], 0.01, 2);
                        }
                    }
                    BulletType::Subsonic => {
                        if fx.settings.enable_subsonic_trails
                            && b.ticks_left % 2 == 0
                            && let Some(sk) = smoke_key
                        {
                            let p = ParticleOptions::simple(sk);
                            b.level.send_particles(host, &p, None, pt, [0.01, 0.01, 0.01], 0.0, 1);
                        }
                    }
                    _ => {}
                }
            }
            survivors.push(b);
        }
    }

    // Apply aggregated entity damage (single combined hurt per target per tick!) + Plate Carrier absorption
    // + special/Minecraft-native ammo effects + kill feed + damage vignette + hitmarker feedback.
    let mut best_feedback: HashMap<u128, HitFeedback> = HashMap::new();
    for hit in entity_hits {
        let was_alive = host
            .living(hit.entity)
            .and_then(|l| l.alive(host))
            .unwrap_or(false);
        let mut final_dmg = hit.total_damage;
        if let Some(vk) = fx.vest_key
            && let Some(uuid) = hit.entity_uuid
            && let Some(target_player) = host.player(uuid)
        {
            let (rem_dmg, _broke) = crate::gameplay::armor::absorb_plate_damage(
                host,
                target_player,
                vk,
                &fx.settings,
                final_dmg,
                hit.armor_ignore,
                hit.headshot,
            );
            final_dmg = rem_dmg;
            if fx.settings.enable_damage_vignette
                && let Some(vchan) = fx.vignette_chan
            {
                let intensity = ((final_dmg / 12.0).clamp(0.25, 1.0) * 255.0) as u8;
                let _ = vchan.send(host, target_player, &vec![1u8, intensity]);
            }
        }

        if final_dmg > 0.01 {
            let dmg_type = if hit.armor_ignore >= 0.5 {
                "minecraft:generic"
            } else {
                "minecraft:arrow"
            };
            let _ = hit.entity.hurt(
                host,
                dmg_type,
                final_dmg,
                Some(hit.shooter_ent),
                Some(hit.shooter_ent),
            );
        }

        // Per-bullet special & Minecraft-native entity impact effects!
        match hit.bullet_type {
            BulletType::Blaze => {
                let _ = hit.entity.hurt(
                    host,
                    "minecraft:on_fire",
                    2.5,
                    Some(hit.shooter_ent),
                    Some(hit.shooter_ent),
                );
                if let Some(fk) = flame_key {
                    let p = ParticleOptions::simple(fk);
                    hit.level
                        .send_particles(host, &p, None, hit.last_loc, [0.22, 0.30, 0.22], 0.06, 8);
                }
            }
            BulletType::DragonsBreath => {
                crate::gameplay::gear::spawn_dragons_breath_cloud(
                    hit.level,
                    hit.shooter_ent,
                    hit.last_loc,
                );
                if let Some(dk) = fx.dragon_breath {
                    let p = ParticleOptions::simple(dk);
                    hit.level
                        .send_particles(host, &p, None, hit.last_loc, [0.3, 0.3, 0.3], 0.04, 12);
                }
            }
            BulletType::TippedPoison
            | BulletType::TippedSlowness
            | BulletType::TippedWeakness
            | BulletType::TippedWither
            | BulletType::TippedSpectral
            | BulletType::TippedLevitation
            | BulletType::TippedHarming
            | BulletType::TippedHealing => {
                if let Some(living) = host.living(hit.entity) {
                    let eff_spec: Option<(Option<EffectKey>, i32, i32)> = match hit.bullet_type {
                        BulletType::TippedPoison => Some((fx.poison, 100, 0)),
                        BulletType::TippedSlowness => Some((fx.slowness, 100, 1)),
                        BulletType::TippedWeakness => Some((fx.weakness, 120, 0)),
                        BulletType::TippedWither => Some((fx.wither, 100, 0)),
                        BulletType::TippedSpectral => Some((fx.glowing, 200, 0)),
                        BulletType::TippedLevitation => Some((fx.levitation, 40, 1)),
                        BulletType::TippedHarming => Some((fx.instant_damage, 1, 0)),
                        BulletType::TippedHealing => Some((fx.instant_health, 1, 0)),
                        _ => None,
                    };
                    if let Some((Some(ek), dur, amp)) = eff_spec {
                        let eff = ActiveEffect::new(ek, dur, amp, false, true, true);
                        let _ = living.add_effect(host, &eff);
                    }
                }
                if let Some(wk) = fx.witch {
                    let p = ParticleOptions::simple(wk);
                    hit.level
                        .send_particles(host, &p, None, hit.last_loc, [0.20, 0.25, 0.20], 0.05, 8);
                }
            }
            _ => {}
        }
        let impact_key = if hit.headshot { crit_key } else { smoke_key };
        if let Some(ik) = impact_key {
            let impact = ParticleOptions::simple(ik);
            hit.level.send_particles(
                host,
                &impact,
                None,
                hit.last_loc,
                [0.08, 0.08, 0.08],
                0.08,
                if hit.headshot { 6 } else { 3 },
            );
        }
        if was_alive {
            let still_alive = host
                .living(hit.entity)
                .and_then(|l| {
                    let a = l.alive(host).unwrap_or(false);
                    let hp = l.health(host).unwrap_or(0.0);
                    Some(a && hp > 0.0)
                })
                .unwrap_or(false);
            if !still_alive {
                emit_kill_event(
                    host,
                    &fx.settings,
                    hit.shooter_ent,
                    hit.shooter_uuid,
                    hit.entity,
                    hit.entity_uuid,
                    &hit.weapon_name,
                    hit.modifiers,
                    fx.kill_feed_chan,
                );
            }
        }
        if let Some(suuid) = hit.shooter_uuid {
            let fb = if hit.headshot {
                HitFeedback::Headshot
            } else {
                HitFeedback::Body
            };
            best_feedback
                .entry(suuid)
                .and_modify(|prev| {
                    if fb == HitFeedback::Headshot {
                        *prev = HitFeedback::Headshot;
                    }
                })
                .or_insert(fb);
        }
    }
    if let Some(chan) = hit_feedback_chan {
        for (suuid, fb) in best_feedback {
            if fb != HitFeedback::None
                && let Some(player) = host.player(suuid)
            {
                let _ = chan.send(host, player, &vec![fb as u8]);
            }
        }
    }
    if fx.settings.enable_suppression_vignette
        && let Some(vchan) = fx.vignette_chan
    {
        for puuid in suppressed_players {
            if let Some(player) = host.player(puuid) {
                let _ = vchan.send(host, player, &vec![0u8, 175u8]);
            }
        }
    }

    // Apply Redstone signal (`1..=15` based on bullseye accuracy) to any struck `minecraft:target` blocks!
    if !target_hits.is_empty() {
        let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
        for (level, pos, power, loc) in target_hits {
            if let Some(powered_state) = target_power_state(host, power) {
                let _ = level.set_block(host, pos, powered_state, flags);
                schedule_target_reset(level, pos);
                if power >= 15 {
                    level.play_sound(
                        host,
                        "minecraft:block.note_block.bell",
                        loc,
                        SoundSource::Blocks,
                        0.65,
                        1.6,
                    );
                }
            }
        }
    }

    survivors
}

/// Detonate an explosive warhead (e.g. RPG-7 HEAT rocket) with LOS-occluded radial blast damage,
/// explosion audio, shockwave particles, nearby glass shattering, and hitmarker feedback!
#[allow(clippy::too_many_arguments)]
fn detonate_explosive_warhead(
    host: &mut dyn ServerHost,
    level: LevelRef,
    shooter_ent: EntityRef,
    shooter_uuid: Option<u128>,
    at: [f64; 3],
    radius: f64,
    max_damage: f32,
    weapon_name: &str,
    fx: &BallisticFxKeys,
    hit_feedback_chan: Option<&ToClient<Vec<u8>>>,
) {
    let smoke_key = fx.smoke;
    let crit_key = fx.crit;
    level.play_sound(
        host,
        "minecraft:entity.generic.explode",
        at,
        SoundSource::Blocks,
        3.0,
        0.78,
    );
    if let Some(sk) = smoke_key {
        let p = ParticleOptions::simple(sk);
        level.send_particles(host, &p, None, at, [1.8, 1.3, 1.8], 0.18, 44);
    }
    if let Some(ck) = crit_key {
        let p = ParticleOptions::simple(ck);
        level.send_particles(host, &p, None, at, [1.5, 1.1, 1.5], 0.40, 38);
    }
    // Shatter fragile glass within 2 blocks of the blast.
    let cx = at[0].floor() as i32;
    let cy = at[1].floor() as i32;
    let cz = at[2].floor() as i32;
    for dx in -2..=2 {
        for dy in -1..=2 {
            for dz in -2..=2 {
                if dx * dx + dy * dy + dz * dz <= 5 {
                    let pos = [cx + dx, cy + dy, cz + dz];
                    if let Some(bkey) = level.block(host, pos)
                        && let Some(name) = host.block_states().name(bkey).ok().map(str::to_string)
                        && is_shatterable_block(host, Some(bkey), &name)
                    {
                        let _ = level.destroy_block(host, pos, false, None, false);
                    }
                }
            }
        }
    }
    let min = [at[0] - radius, at[1] - radius, at[2] - radius];
    let max = [at[0] + radius, at[1] + radius, at[2] + radius];
    let los_origin = [at[0], at[1] + 0.25, at[2]];
    let mut hit_any = false;
    for ent in level.entities_in(host, min, max).unwrap_or_default() {
        let Some(pos) = ent.position(host) else {
            continue;
        };
        if !is_hittable_entity(host, ent, fx.destructible_entities) {
            continue;
        }
        let target_pt = ent
            .eye_position(host)
            .unwrap_or([pos[0], pos[1] + 0.9, pos[2]]);
        let d = ((target_pt[0] - at[0]).powi(2)
            + (target_pt[1] - at[1]).powi(2)
            + (target_pt[2] - at[2]).powi(2))
        .sqrt();
        if d <= radius
            && !level
                .clip(host, los_origin, target_pt, ClipBlock::Collider, ClipFluid::None)
                .is_some_and(|h| !h.miss)
        {
            let was_alive = host
                .living(ent)
                .and_then(|l| l.alive(host))
                .unwrap_or(false);
            let falloff = (1.0 - (d / radius) as f32).clamp(0.18, 1.0);
            let _ = ent.hurt(
                host,
                "minecraft:explosion",
                max_damage * falloff,
                Some(shooter_ent),
                Some(shooter_ent),
            );
            hit_any = true;
            if was_alive {
                let still_alive = host
                    .living(ent)
                    .and_then(|l| {
                        let a = l.alive(host).unwrap_or(false);
                        let hp = l.health(host).unwrap_or(0.0);
                        Some(a && hp > 0.0)
                    })
                    .unwrap_or(false);
                if !still_alive {
                    let victim_uuid = ent.uuid(host);
                    emit_kill_event(
                        host,
                        &fx.settings,
                        shooter_ent,
                        shooter_uuid,
                        ent,
                        victim_uuid,
                        weapon_name,
                        MOD_EXPLOSIVE,
                        fx.kill_feed_chan,
                    );
                }
            }
        }
    }
    if hit_any
        && let Some(suuid) = shooter_uuid
        && let Some(chan) = hit_feedback_chan
        && let Some(player) = host.player(suuid)
    {
        let _ = chan.send(host, player, &vec![HitFeedback::Body as u8]);
    }
}

/// Tag-driven shatterable glass / ice test (`#strikeforce:shatterable`, `#c:glass_blocks`, `#c:glass_panes`),
/// strictly excluding `#strikeforce:impenetrable` (e.g. `strikeforce:bulletproof_glass`).
fn is_shatterable_block(host: &dyn ServerHost, bkey: Option<BlockKey>, block_id: &str) -> bool {
    if block_id == "strikeforce:bulletproof_glass" {
        return false;
    }
    if let Some(bk) = bkey {
        if host.block_in_tag(bk, "strikeforce:impenetrable").unwrap_or(false) {
            return false;
        }
        if crate::gameplay::gear::block_in_any_tag(
            host,
            bk,
            &["strikeforce:shatterable", "c:glass_blocks", "c:glass_panes"],
        ) {
            return true;
        }
    }
    let raw = block_id.split_once(':').map(|(_, p)| p).unwrap_or(block_id);
    raw == "glass"
        || raw == "tinted_glass"
        || raw == "glass_pane"
        || raw.ends_with("_stained_glass")
        || raw.ends_with("_stained_glass_pane")
        || raw == "ice"
}

/// Tag-driven `(penetration_cost, damage_retention)` using Minecraft & Strike Force datapack block tags
/// (`#strikeforce:impenetrable`, `#strikeforce:pen_soft`, `#strikeforce:pen_thin`, `#strikeforce:pen_medium`,
/// `#strikeforce:pen_heavy`, plus vanilla tags like `#minecraft:leaves`, `#minecraft:planks`, `#minecraft:mineable/axe`,
/// `#minecraft:wither_immune`, `#minecraft:needs_diamond_tool`) so both vanilla and modded blocks work automatically!
fn material_penetration_cost(
    host: &dyn ServerHost,
    bkey: Option<BlockKey>,
    block_id: &str,
) -> Option<(f32, f32)> {
    let raw = block_id.split_once(':').map(|(_, p)| p).unwrap_or(block_id);
    if raw.is_empty() {
        return None;
    }
    if let Some(bk) = bkey {
        // 1. Impenetrable armor / bedrock / obsidian / metal blocks / bulletproof glass.
        if crate::gameplay::gear::block_in_any_tag(
            host,
            bk,
            &[
                "strikeforce:impenetrable",
                "minecraft:wither_immune",
                "minecraft:dragon_immune",
                "minecraft:needs_diamond_tool",
                "minecraft:beacon_base_blocks",
            ],
        ) {
            return None;
        }
        // 2. Soft foliage, wool, carpets, banners, beds, snow, crops -> minimal drag.
        if crate::gameplay::gear::block_in_any_tag(
            host,
            bk,
            &[
                "strikeforce:pen_soft",
                "minecraft:leaves",
                "minecraft:wool",
                "minecraft:wool_carpets",
                "minecraft:banners",
                "minecraft:beds",
                "minecraft:snow",
                "minecraft:flowers",
                "minecraft:tall_flowers",
                "minecraft:saplings",
                "minecraft:crops",
                "minecraft:replaceable_by_trees",
            ],
        ) {
            return Some((0.22, 0.90));
        }
        // 3. Thin wood / doors / trapdoors / fences / signs / climbables.
        if crate::gameplay::gear::block_in_any_tag(
            host,
            bk,
            &[
                "strikeforce:pen_thin",
                "minecraft:doors",
                "minecraft:trapdoors",
                "minecraft:fences",
                "minecraft:fence_gates",
                "minecraft:all_signs",
                "minecraft:climbable",
                "minecraft:wooden_buttons",
                "minecraft:wooden_pressure_plates",
            ],
        ) {
            return Some((0.45, 0.78));
        }
        // 4. Solid timber, logs, dirt, sand, terracotta, axe/shovel-mineable blocks.
        if crate::gameplay::gear::block_in_any_tag(
            host,
            bk,
            &[
                "strikeforce:pen_medium",
                "minecraft:planks",
                "minecraft:logs",
                "minecraft:wooden_slabs",
                "minecraft:wooden_stairs",
                "minecraft:dirt",
                "minecraft:sand",
                "minecraft:terracotta",
                "minecraft:mineable/axe",
                "minecraft:mineable/shovel",
            ],
        ) {
            return Some((0.88, 0.64));
        }
        // 5. Light masonry / stone (high-caliber rifles & snipers punch through 1 layer; heavy iron-tier blocks stop rounds).
        if !host
            .block_in_tag(bk, "minecraft:needs_iron_tool")
            .unwrap_or(false)
            && !raw.contains("deepslate")
            && !raw.contains("blackstone")
            && !raw.contains("concrete")
            && !raw.contains("end_stone")
            && crate::gameplay::gear::block_in_any_tag(
                host,
                bk,
                &[
                    "strikeforce:pen_heavy",
                    "minecraft:base_stone_overworld",
                    "minecraft:base_stone_nether",
                    "minecraft:stone_bricks",
                    "minecraft:slabs",
                    "minecraft:stairs",
                    "minecraft:walls",
                    "minecraft:mineable/pickaxe",
                ],
            )
        {
            return Some((1.75, 0.44));
        }
    }
    None
}

/// Play a tactical mechanical sound cue on the server at the player's position.
pub fn handle_server_sound_cue(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    cue: SoundCueKind,
) {
    let ent = player.entity();
    let (Some(level), Some(pos)) = (ent.level(host), ent.eye_position(host)) else {
        return;
    };
    let (sound, vol, pitch) = match cue {
        SoundCueKind::DryClick => ("minecraft:block.lever.click", 0.75, 1.8),
        SoundCueKind::ReloadTactical => ("minecraft:block.iron_trapdoor.close", 0.7, 1.35),
        SoundCueKind::ReloadEmpty => ("minecraft:block.iron_trapdoor.open", 0.8, 1.15),
        SoundCueKind::ClearJam => ("minecraft:item.crossbow.loading_end", 0.85, 1.25),
    };
    level.play_sound(host, sound, pos, SoundSource::Players, vol, pitch);
}

#[inline]
fn look_dir(yaw_deg: f32, pitch_deg: f32) -> DVec3 {
    crate::math::camera_look_dir(yaw_deg, pitch_deg)
}

/// Map a Minecraft block id (e.g. `"minecraft:oak_planks"`, `"minecraft:grass_block"`) to
/// its block-break particle texture sprite and RGB tint.
fn block_particle_sprite(block_id: &str) -> (String, u32) {
    let (ns, raw) = match block_id.split_once(':') {
        Some((n, p)) => (n, p),
        None => ("minecraft", block_id),
    };
    let (tex_name, tint) = match raw {
        "grass_block" | "mycelium" | "podzol" => ("dirt".to_string(), 0xFFFFFF),
        "snow_block" | "snow" => ("snow".to_string(), 0xFFFFFF),
        "quartz_block" => ("quartz_block_side".to_string(), 0xFFFFFF),
        "tnt" => ("tnt_side".to_string(), 0xFFFFFF),
        "crafting_table" => ("crafting_table_side".to_string(), 0xFFFFFF),
        "furnace" => ("furnace_side".to_string(), 0xFFFFFF),
        "hay_block" => ("hay_block_side".to_string(), 0xFFFFFF),
        other if other.ends_with("_leaves") => (other.to_string(), 0x59AE30),
        other if other.ends_with("_slab") => {
            let base = other.trim_end_matches("_slab");
            (slab_or_stair_base(base), 0xFFFFFF)
        }
        other if other.ends_with("_stairs") => {
            let base = other.trim_end_matches("_stairs");
            (slab_or_stair_base(base), 0xFFFFFF)
        }
        other => (other.to_string(), 0xFFFFFF),
    };
    if ns == "minecraft" {
        (format!("block/{tex_name}"), tint)
    } else {
        (format!("{ns}:block/{tex_name}"), tint)
    }
}

fn slab_or_stair_base(base: &str) -> String {
    match base {
        "oak" | "spruce" | "birch" | "jungle" | "acacia" | "dark_oak" | "mangrove" | "cherry"
        | "bamboo" | "crimson" | "warped" => format!("{base}_planks"),
        "stone_brick" => "stone_bricks".to_string(),
        "brick" => "bricks".to_string(),
        "deepslate_brick" => "deepslate_bricks".to_string(),
        "deepslate_tile" => "deepslate_tiles".to_string(),
        other => other.to_string(),
    }
}
