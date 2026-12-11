//! Server-side CS:GO throwable physics, detonation, effect zones, fire arcs, and multiplayer FX sync.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use glam::DVec3;
use mod_api::{
    ActiveEffect, BlockFace, BlockKey, BlockState, BlockUpdateFlags, ClipBlock, ClipFluid,
    EffectKey, EntityRef, Hand, ItemKey, LevelRef, ParticleKey, ParticleOptions, PlayerRef,
    ServerHost, SoundSource, ToClient,
};

use crate::pack::weapon::ModSettings;

use super::GrenadeKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EffectZoneKind {
    SmokeCloud,
    DecoyBurst,
    MolotovFire,
    DragonsBreathCloud,
}

#[derive(Clone, Debug)]
struct ActiveEffectZone {
    kind: EffectZoneKind,
    level: LevelRef,
    thrower: EntityRef,
    pos: DVec3,
    ticks_left: u16,
    max_ticks: u16,
    next_burst_tick: u16,
    burst_seq: u16,
}

#[derive(Clone, Debug)]
struct ActiveGrenade {
    kind: GrenadeKind,
    level: LevelRef,
    thrower: EntityRef,
    pos: DVec3,
    vel: DVec3,
    rot: [f32; 3],
    fuse_ticks: u16,
    age_ticks: u16,
}

#[derive(Clone, Debug)]
struct ActiveFireArc {
    level: LevelRef,
    pos: DVec3,
    vel: DVec3,
    ticks_left: u16,
}

static ACTIVE_GRENADES: OnceLock<Mutex<Vec<ActiveGrenade>>> = OnceLock::new();
static ACTIVE_ZONES: OnceLock<Mutex<Vec<ActiveEffectZone>>> = OnceLock::new();
static ACTIVE_FIRE_ARCS: OnceLock<Mutex<Vec<ActiveFireArc>>> = OnceLock::new();
static THROW_COOLDOWNS: OnceLock<Mutex<HashMap<u128, u64>>> = OnceLock::new();
static FIRE_BLOCK_STATE: OnceLock<Option<BlockState>> = OnceLock::new();
static SERVER_TICK_COUNTER: AtomicU64 = AtomicU64::new(0);
static LAST_FX_NONEMPTY: AtomicBool = AtomicBool::new(false);

fn cached_fire_state(host: &dyn ServerHost) -> Option<BlockState> {
    *FIRE_BLOCK_STATE.get_or_init(|| host.block_state_id("minecraft:fire"))
}


fn has_line_of_sight(host: &dyn ServerHost, level: LevelRef, from: [f64; 3], to: [f64; 3]) -> bool {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    if dx * dx + dy * dy + dz * dz < 0.04 {
        return true;
    }
    !level
        .clip(host, from, to, ClipBlock::Collider, ClipFluid::None)
        .is_some_and(|h| !h.miss)
}

const THROWABLE_ITEM_IDS: [&str; 5] = [
    "strikeforce:frag_grenade",
    "strikeforce:stun_grenade",
    "strikeforce:smoke_grenade",
    "strikeforce:decoy_grenade",
    "strikeforce:molotov",
];

fn grenades() -> &'static Mutex<Vec<ActiveGrenade>> {
    ACTIVE_GRENADES.get_or_init(|| Mutex::new(Vec::new()))
}

fn zones() -> &'static Mutex<Vec<ActiveEffectZone>> {
    ACTIVE_ZONES.get_or_init(|| Mutex::new(Vec::new()))
}

fn fire_arcs() -> &'static Mutex<Vec<ActiveFireArc>> {
    ACTIVE_FIRE_ARCS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Check whether a world-space bullet segment `[start, end]` passes through any active Smoke Grenade cloud
/// in `level` (used for the CS:GO-style `[SMOKE]` kill feed modifier!).
pub fn is_ray_through_smoke(level: LevelRef, start: [f64; 3], end: [f64; 3]) -> bool {
    let list = zones().lock().unwrap_or_else(|e| e.into_inner());
    if list.is_empty() {
        return false;
    }
    let a = DVec3::new(start[0], start[1], start[2]);
    let b = DVec3::new(end[0], end[1], end[2]);
    let ab = b - a;
    let ab_len2 = ab.length_squared();
    const SMOKE_RADIUS_SQ: f64 = 4.2 * 4.2;
    for zone in list.iter() {
        if zone.kind != EffectZoneKind::SmokeCloud || zone.level != level {
            continue;
        }
        let center = DVec3::new(zone.pos.x, zone.pos.y + 1.5, zone.pos.z);
        let t = if ab_len2 > 1e-6 {
            ((center - a).dot(ab) / ab_len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let closest = a + ab * t;
        if closest.distance_squared(center) <= SMOKE_RADIUS_SQ {
            return true;
        }
    }
    false
}


pub fn throw_grenade(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    expected_item: ItemKey,
    kind: GrenadeKind,
    settings: &ModSettings,
) -> bool {
    let ent = player.entity();
    let (Some(level), Some(eye), Some(rot)) =
        (ent.level(host), ent.eye_position(host), ent.rotation(host))
    else {
        return false;
    };

    // Check active projectile cap BEFORE consuming the item or applying cooldown!
    {
        let list = grenades().lock().unwrap_or_else(|e| e.into_inner());
        if list.len() >= 32 {
            return false;
        }
    }

    let cd_ticks = settings.throw_cooldown_ticks;
    let now_tick = SERVER_TICK_COUNTER.load(Ordering::Relaxed);
    if let Some(uuid) = ent.uuid(host) {
        let mut cds = THROW_COOLDOWNS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(&ready_at) = cds.get(&uuid)
            && now_tick < ready_at
        {
            return false;
        }
        cds.insert(uuid, now_tick + cd_ticks);
        if cds.len() > 256 {
            cds.retain(|_, &mut ready_at| ready_at > now_tick);
        }
    }
    for item_id in THROWABLE_ITEM_IDS {
        let _ = player.set_item_cooldown(host, item_id, cd_ticks as i32);
    }

    // Consume 1 grenade from the EXACT hand used (`Hand::Main` = selected hotbar slot, `Hand::Off` = slot 40)
    // and verify the item ID matches so throwing from offhand NEVER deletes a main-hand gun!
    if !player.is_creative(host).unwrap_or(false) {
        let target_slot: Option<u32> = match hand {
            Hand::Main => player.selected_slot(host).map(|s| s as u32),
            Hand::Off => Some(40),
        };
        if let Some(slot) = target_slot
            && let Some(slots) = player.inventory_slots(host)
            && let Some((_, mut stack)) = slots
                .into_iter()
                .find(|(i, s)| *i == slot && s.item() == expected_item)
        {
            let left = stack.count().saturating_sub(1);
            if left == 0 {
                let _ = player.set_inventory_slot(host, slot, None);
            } else {
                let _ = stack.set_count(left);
                let _ = player.update_inventory_slot(host, slot, stack);
            }
        }
    }

    let dir = crate::math::camera_look_dir(rot[0], rot[1]);
    let start = DVec3::new(eye[0], eye[1] - 0.1, eye[2]) + dir * 0.45;
    let vel = dir * settings.throw_speed + DVec3::new(0.0, 0.16, 0.0);

    level.play_sound(
        host,
        "minecraft:entity.snowball.throw",
        eye,
        SoundSource::Players,
        0.9,
        0.75,
    );

    let mut list = grenades().lock().unwrap_or_else(|e| e.into_inner());
    if list.len() < 32 {
        list.push(ActiveGrenade {
            kind,
            level,
            thrower: ent,
            pos: start,
            vel,
            rot: [0.0, rot[0].to_radians(), 0.0],
            fuse_ticks: match kind {
                GrenadeKind::Frag => settings.frag_fuse_ticks,
                GrenadeKind::Stun => settings.stun_fuse_ticks,
                GrenadeKind::Smoke => settings.smoke_fuse_ticks,
                GrenadeKind::Decoy => settings.decoy_fuse_ticks,
                GrenadeKind::Molotov => 100, // shatters immediately on first solid impact
            },
            age_ticks: 0,
        });
    }
    true
}

/// Step all active server-side grenades and lingering CS:GO zones (Smoke cloud, Decoy bursts, Molotov fire).
#[allow(clippy::too_many_arguments)]
pub fn tick_grenades(
    host: &mut dyn ServerHost,
    settings: &ModSettings,
    smoke_key: Option<ParticleKey>,
    campfire_smoke_key: Option<ParticleKey>,
    cloud_key: Option<ParticleKey>,
    flame_key: Option<ParticleKey>,
    crit_key: Option<ParticleKey>,
    dragon_breath_key: Option<ParticleKey>,
    blindness_key: Option<EffectKey>,
    slowness_key: Option<EffectKey>,
    flashbang_chan: Option<&ToClient<Vec<u8>>>,
    decoy_sound_chan: Option<&ToClient<Vec<u8>>>,
    world_fx_chan: Option<&ToClient<Vec<u8>>>,
) {
    SERVER_TICK_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut ready = Vec::new();
    let active_list = {
        let mut list = grenades().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *list)
    };
    let mut keep_grens = Vec::with_capacity(active_list.len());
    for mut g in active_list {
        g.vel.y -= settings.throw_gravity;
        g.vel *= 0.99;
        let next = g.pos + g.vel;
        let mut shattered = false;
        if let Some(hit) = g.level.clip(
            host,
            [g.pos.x, g.pos.y, g.pos.z],
            [next.x, next.y, next.z],
            ClipBlock::Collider,
            ClipFluid::None,
        ) && !hit.miss
        {
            let normal = match hit.face {
                BlockFace::Up => DVec3::Y,
                BlockFace::Down => DVec3::NEG_Y,
                BlockFace::North => DVec3::NEG_Z,
                BlockFace::South => DVec3::Z,
                BlockFace::East => DVec3::X,
                BlockFace::West => DVec3::NEG_X,
                _ => DVec3::Y,
            };
            g.pos = DVec3::new(hit.location[0], hit.location[1], hit.location[2]) + normal * 0.05;
            if g.kind == GrenadeKind::Molotov {
                // Molotov Cocktail shatters immediately on first solid impact!
                shattered = true;
            } else {
                // True face-normal reflection so grenades bounce cleanly off vertical walls & ceilings
                // and NEVER freeze mid-air on walls!
                let vn = g.vel.dot(normal);
                let speed_sq = g.vel.length_squared();
                if matches!(hit.face, BlockFace::Up) && vn.abs() <= 0.08 && speed_sq <= 0.03 {
                    g.vel = DVec3::ZERO;
                } else {
                    if vn < 0.0 {
                        g.vel -= normal * (1.42 * vn);
                    }
                    // Apply surface friction on the tangential components.
                    let tang = g.vel - normal * g.vel.dot(normal);
                    g.vel = normal * g.vel.dot(normal) + tang * 0.62;
                    if speed_sq > 0.015 {
                        g.level.play_sound(
                            host,
                            "minecraft:block.chain.step",
                            hit.location,
                            SoundSource::Blocks,
                            0.7,
                            1.45,
                        );
                    }
                }
            }
        } else {
            g.pos = next;
            if g.vel.length_squared() > 0.002 {
                g.rot[0] += 0.38;
                g.rot[2] += 0.24;
            }
        }
        g.age_ticks = g.age_ticks.saturating_add(1);
        if g.kind == GrenadeKind::Molotov {
            // Wait `molotov_trail_delay_ticks` (default 5 ticks = 0.25s) before spawning flame trail
            // so the fire particles never block the thrower's view right after release!
            if g.age_ticks >= settings.molotov_trail_delay_ticks
                && let Some(fk) = flame_key
            {
                let p = ParticleOptions::simple(fk);
                g.level.send_particles(
                    host,
                    &p,
                    None,
                    [g.pos.x, g.pos.y + 0.10, g.pos.z],
                    [0.04, 0.04, 0.04],
                    0.02,
                    2,
                );
            }
        } else if let Some(sk) = smoke_key {
            let p = ParticleOptions::simple(sk);
            g.level.send_particles(
                host,
                &p,
                None,
                [g.pos.x, g.pos.y + 0.08, g.pos.z],
                [0.02, 0.02, 0.02],
                0.01,
                1,
            );
        }
        if shattered || g.fuse_ticks <= 1 {
            ready.push((g, shattered));
        } else {
            g.fuse_ticks -= 1;
            keep_grens.push(g);
        }
    }
    if !keep_grens.is_empty() {
        let mut list = grenades().lock().unwrap_or_else(|e| e.into_inner());
        list.extend(keep_grens);
    }

    for (g, shattered) in ready {
        detonate_grenade(
            host,
            settings,
            &g,
            shattered,
            smoke_key,
            campfire_smoke_key,
            cloud_key,
            flame_key,
            crit_key,
            blindness_key,
            slowness_key,
            flashbang_chan,
        );
    }

    tick_fire_arcs(host, flame_key, smoke_key);
    tick_effect_zones(
        host,
        smoke_key,
        campfire_smoke_key,
        cloud_key,
        flame_key,
        crit_key,
        dragon_breath_key,
        decoy_sound_chan,
    );

    // Sync active 3D grenades, flying RPG-7 rockets (`kind=5`), & smoke clouds to every connected player!
    if let Some(fx_chan) = world_fx_chan {
        let mut g_snap: Vec<(LevelRef, [f64; 3], [f32; 3], u8)> = {
            let list = grenades().lock().unwrap_or_else(|e| e.into_inner());
            list.iter()
                .map(|g| (g.level, [g.pos.x, g.pos.y, g.pos.z], g.rot, g.kind.as_u8()))
                .collect()
        };
        for (lvl, pos, rot) in crate::gameplay::ballistics::snapshot_active_rockets() {
            g_snap.push((lvl, pos, rot, 5));
        }
        let s_snap: Vec<(LevelRef, [f64; 3], f32, f32)> = {
            let z = zones().lock().unwrap_or_else(|e| e.into_inner());
            z.iter()
                .filter(|zone| zone.kind == EffectZoneKind::SmokeCloud)
                .map(|zone| {
                    let max_s = (zone.max_ticks.max(1) as f32) / 20.0;
                    let age_s = (zone.max_ticks.saturating_sub(zone.ticks_left) as f32) / 20.0;
                    (zone.level, [zone.pos.x, zone.pos.y, zone.pos.z], age_s, max_s)
                })
                .collect()
        };
        let nonempty = !g_snap.is_empty() || !s_snap.is_empty();
        let was_nonempty = LAST_FX_NONEMPTY.swap(nonempty, Ordering::Relaxed);
        if nonempty || was_nonempty {
            let players = host.players().server_players();
            for player in players {
                let Some(plevel) = player.entity().level(host) else {
                    continue;
                };
                let pg: Vec<_> = g_snap
                    .iter()
                    .filter(|(lv, _, _, _)| *lv == plevel)
                    .take(32)
                    .collect();
                let ps: Vec<_> = s_snap
                    .iter()
                    .filter(|(lv, _, _, _)| *lv == plevel)
                    .take(24)
                    .collect();
                let mut payload = Vec::with_capacity(2 + pg.len() * 25 + ps.len() * 20);
                payload.push(pg.len() as u8);
                for (_, p, r, k) in pg {
                    payload.extend_from_slice(&(p[0] as f32).to_le_bytes());
                    payload.extend_from_slice(&(p[1] as f32).to_le_bytes());
                    payload.extend_from_slice(&(p[2] as f32).to_le_bytes());
                    payload.extend_from_slice(&r[0].to_le_bytes());
                    payload.extend_from_slice(&r[1].to_le_bytes());
                    payload.extend_from_slice(&r[2].to_le_bytes());
                    payload.push(*k);
                }
                payload.push(ps.len() as u8);
                for (_, p, age_s, max_s) in ps {
                    payload.extend_from_slice(&(p[0] as f32).to_le_bytes());
                    payload.extend_from_slice(&(p[1] as f32).to_le_bytes());
                    payload.extend_from_slice(&(p[2] as f32).to_le_bytes());
                    payload.extend_from_slice(&age_s.to_le_bytes());
                    payload.extend_from_slice(&max_s.to_le_bytes());
                }
                let _ = fx_chan.send(host, player, &payload);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn detonate_grenade(
    host: &mut dyn ServerHost,
    settings: &ModSettings,
    g: &ActiveGrenade,
    shattered: bool,
    smoke_key: Option<ParticleKey>,
    campfire_smoke_key: Option<ParticleKey>,
    cloud_key: Option<ParticleKey>,
    flame_key: Option<ParticleKey>,
    crit_key: Option<ParticleKey>,
    blindness_key: Option<EffectKey>,
    slowness_key: Option<EffectKey>,
    flashbang_chan: Option<&ToClient<Vec<u8>>>,
) {
    let at = [g.pos.x, g.pos.y, g.pos.z];
    let los_origin = [at[0], at[1] + 0.20, at[2]];
    match g.kind {
        GrenadeKind::Frag => {
            // Crisp blast sound + shockwave cloud + LOS-occluded shrapnel (no double damage, no through-wall hits!).
            g.level.play_sound(
                host,
                "minecraft:entity.generic.explode",
                at,
                SoundSource::Blocks,
                2.6,
                0.88,
            );
            if let Some(clk) = cloud_key.or(smoke_key) {
                let p = ParticleOptions::simple(clk);
                g.level.send_particles(host, &p, None, at, [1.4, 1.0, 1.4], 0.18, 36);
            }
            let radius = settings.frag_radius;
            let min = [at[0] - radius, at[1] - radius, at[2] - radius];
            let max = [at[0] + radius, at[1] + radius, at[2] + radius];
            for ent in g.level.entities_in(host, min, max).unwrap_or_default() {
                let Some(pos) = ent.position(host) else {
                    continue;
                };
                let target_pt = ent
                    .eye_position(host)
                    .unwrap_or([pos[0], pos[1] + 0.9, pos[2]]);
                let d = ((target_pt[0] - at[0]).powi(2)
                    + (target_pt[1] - at[1]).powi(2)
                    + (target_pt[2] - at[2]).powi(2))
                .sqrt();
                if d <= radius
                    && host.living(ent).is_some()
                    && (has_line_of_sight(host, g.level, los_origin, target_pt)
                        || has_line_of_sight(
                            host,
                            g.level,
                            los_origin,
                            [pos[0], pos[1] + 0.4, pos[2]],
                        ))
                {
                    let falloff = (1.0 - (d / radius) as f32).clamp(0.12, 1.0);
                    let _ = ent.hurt(
                        host,
                        "minecraft:explosion",
                        settings.frag_damage * falloff,
                        Some(g.thrower),
                        Some(g.thrower),
                    );
                }
            }
            if let Some(ck) = crit_key {
                let p = ParticleOptions::simple(ck);
                g.level.send_particles(host, &p, None, at, [1.2, 0.8, 1.2], 0.35, 32);
            }
        }
        GrenadeKind::Stun => {
            g.level.play_sound(
                host,
                "minecraft:entity.firework_rocket.large_blast",
                at,
                SoundSource::Players,
                2.2,
                1.6,
            );
            if let Some(ck) = crit_key {
                let p = ParticleOptions::simple(ck);
                g.level.send_particles(host, &p, None, at, [1.6, 1.0, 1.6], 0.25, 45);
            }
            if let Some(sk) = smoke_key {
                let p = ParticleOptions::simple(sk);
                g.level.send_particles(host, &p, None, at, [1.0, 0.6, 1.0], 0.12, 20);
            }
            let radius = settings.stun_radius;
            let min = [at[0] - radius, at[1] - radius, at[2] - radius];
            let max = [at[0] + radius, at[1] + radius, at[2] + radius];
            let nearby = g.level.entities_in(host, min, max).unwrap_or_default();
            for ent in nearby {
                let Some(eye) = ent.eye_position(host).or_else(|| ent.position(host)) else {
                    continue;
                };
                let to_flash = DVec3::new(at[0] - eye[0], at[1] - eye[1], at[2] - eye[2]);
                let d = to_flash.length();
                if d > radius || !has_line_of_sight(host, g.level, los_origin, eye) {
                    continue;
                }
                if let Some(uuid) = ent.uuid(host)
                    && let Some(player) = host.player(uuid)
                {
                    // Players receive pure CS:GO snow-white screen overlay + tinnitus (LOS-occluded!).
                    if let Some(chan) = flashbang_chan {
                        let dist_f = (1.18 - (d / radius) as f32).clamp(0.35, 1.0);
                        let look_f = if let Some(rot) = ent.rotation(host) {
                            let fwd = crate::math::camera_look_dir(rot[0], rot[1]);
                            let dot = fwd.dot(to_flash.normalize_or_zero()) as f32;
                            (0.65 + 0.55 * (dot + 0.35).clamp(0.0, 1.0)).min(1.0)
                        } else {
                            1.0
                        };
                        let intensity = (dist_f * look_f).clamp(0.35, 1.0);
                        let byte = (intensity * 255.0).round().clamp(1.0, 255.0) as u8;
                        let _ = chan.send(host, player, &vec![byte]);
                    }
                } else if let Some(living) = host.living(ent) {
                    let dist_factor = (1.0 - (d / radius) as f32).clamp(0.15, 1.0);
                    let ticks = (110.0 * dist_factor) as i32;
                    if let Some(bk) = blindness_key {
                        let eff = ActiveEffect::new(bk, ticks, 0, false, true, true);
                        let _ = living.add_effect(host, &eff);
                    }
                    if let Some(slk) = slowness_key {
                        let eff = ActiveEffect::new(slk, ticks, 3, false, true, true);
                        let _ = living.add_effect(host, &eff);
                    }
                }
            }
        }
        GrenadeKind::Smoke => {
            // CS:GO Smoke pop + hiss + huge 44-second opaque smoke dome (giant 3D puffs + dense big MC particles!)
            g.level.play_sound(
                host,
                "minecraft:block.fire.extinguish",
                at,
                SoundSource::Players,
                1.6,
                0.72,
            );
            if let Some(csk) = campfire_smoke_key.or(smoke_key) {
                let p = ParticleOptions::simple(csk);
                g.level.send_particles(
                    host,
                    &p,
                    None,
                    [at[0], at[1] + 1.35, at[2]],
                    [3.0, 1.35, 3.0],
                    0.004,
                    44,
                );
            }
            if let Some(clk) = cloud_key {
                let p = ParticleOptions::simple(clk);
                g.level.send_particles(
                    host,
                    &p,
                    None,
                    [at[0], at[1] + 1.25, at[2]],
                    [3.2, 1.45, 3.2],
                    0.012,
                    48,
                );
            }
            let mut z = zones().lock().unwrap_or_else(|e| e.into_inner());
            if z.len() < 24 {
                z.push(ActiveEffectZone {
                    kind: EffectZoneKind::SmokeCloud,
                    level: g.level,
                    thrower: g.thrower,
                    pos: g.pos,
                    ticks_left: settings.smoke_duration_ticks,
                    max_ticks: settings.smoke_duration_ticks,
                    next_burst_tick: 0,
                    burst_seq: 0,
                });
            }
        }
        GrenadeKind::Decoy => {
            // CS:GO Decoy: activates and fires periodic fake rifle bursts, then pops!
            g.level.play_sound(
                host,
                "minecraft:block.dispenser.launch",
                at,
                SoundSource::Players,
                1.2,
                0.85,
            );
            let mut z = zones().lock().unwrap_or_else(|e| e.into_inner());
            if z.len() < 24 {
                z.push(ActiveEffectZone {
                    kind: EffectZoneKind::DecoyBurst,
                    level: g.level,
                    thrower: g.thrower,
                    pos: g.pos,
                    ticks_left: settings.decoy_duration_ticks,
                    max_ticks: settings.decoy_duration_ticks,
                    next_burst_tick: 4,
                    burst_seq: 0,
                });
            }
        }
        GrenadeKind::Molotov => {
            // CS:GO Molotov: glass shatter + fire roar + ignite center + 18 quadratic-arc flying fire
            // droplets that leave flame trails and light real `minecraft:fire` blocks wherever they land!
            g.level.play_sound(
                host,
                "minecraft:block.glass.break",
                at,
                SoundSource::Blocks,
                1.6,
                0.95,
            );
            g.level.play_sound(
                host,
                "minecraft:item.firecharge.use",
                at,
                SoundSource::Players,
                1.8,
                0.78,
            );
            // Always ignite a full 2-block radius immediately on impact, PLUS launch 18 quadratic fire arcs!
            let cx = at[0].floor() as i32;
            let cy = at[1].floor() as i32;
            let cz = at[2].floor() as i32;
            for dx in -2..=2 {
                for dz in -2..=2 {
                    if dx * dx + dz * dz <= 5 {
                        try_ignite_block(host, g.level, [cx + dx, cy, cz + dz]);
                    }
                }
            }
            if let Some(fk) = flame_key {
                let p = ParticleOptions::simple(fk);
                g.level.send_particles(
                    host,
                    &p,
                    None,
                    [at[0], at[1] + 0.35, at[2]],
                    [1.6, 0.5, 1.6],
                    0.10,
                    44,
                );
            }
            // Spawn 18 burning fuel globs flying outward in parabolic quadratic arcs!
            {
                let mut arcs = fire_arcs().lock().unwrap_or_else(|e| e.into_inner());
                let seed = ((at[0] * 17.3 + at[1] * 31.7 + at[2] * 53.1).abs() * 1000.0) as u32;
                for k in 0..18u32 {
                    if arcs.len() >= 96 {
                        break;
                    }
                    let h = seed.wrapping_add(k.wrapping_mul(2654435761));
                    let angle = (k as f64 / 18.0) * std::f64::consts::TAU
                        + (((h & 0xFF) as f64 / 255.0) - 0.5) * 0.28;
                    let horiz = 0.10 + (((h >> 8) & 0xFF) as f64 / 255.0) * 0.16;
                    let vy = 0.18 + (((h >> 16) & 0xFF) as f64 / 255.0) * 0.18;
                    arcs.push(ActiveFireArc {
                        level: g.level,
                        pos: DVec3::new(at[0], at[1] + 0.20, at[2]),
                        vel: DVec3::new(angle.cos() * horiz, vy, angle.sin() * horiz),
                        ticks_left: settings.molotov_arc_max_ticks,
                    });
                }
            }
            // Only create the lingering fire pool when shattered on a surface (not floating mid-air!).
            if shattered {
                let mut z = zones().lock().unwrap_or_else(|e| e.into_inner());
                if z.len() < 24 {
                    z.push(ActiveEffectZone {
                        kind: EffectZoneKind::MolotovFire,
                        level: g.level,
                        thrower: g.thrower,
                        pos: g.pos,
                        ticks_left: settings.molotov_burn_ticks,
                        max_ticks: settings.molotov_burn_ticks,
                        next_burst_tick: 0,
                        burst_seq: 0,
                    });
                }
            }
        }
    }
}

/// Spawn a short-lived lingering purple Minecraft Dragon's Breath acid cloud on bullet impact!
pub fn spawn_dragons_breath_cloud(level: LevelRef, thrower: EntityRef, pos: [f64; 3]) {
    let mut z = zones().lock().unwrap_or_else(|e| e.into_inner());
    if z.len() < 32 {
        z.push(ActiveEffectZone {
            kind: EffectZoneKind::DragonsBreathCloud,
            level,
            thrower,
            pos: DVec3::new(pos[0], pos[1], pos[2]),
            ticks_left: 80, // 4.0 seconds
            max_ticks: 80,
            next_burst_tick: 0,
            burst_seq: 0,
        });
    }
}

/// Check whether `bkey` belongs to any of the given Minecraft block tags (`host.block_in_tag`).
#[inline]
pub fn block_in_any_tag(host: &dyn ServerHost, bkey: BlockKey, tags: &[&str]) -> bool {
    tags.iter()
        .any(|t| host.block_in_tag(bkey, t).unwrap_or(false))
}

/// Tag-driven flammability test using `#strikeforce:flammable` + vanilla flammable Minecraft block tags
/// (leaves, logs that burn, planks, wool, carpets, fences, doors, flowers, beds, banners, etc.).
pub fn is_block_flammable(host: &dyn ServerHost, bkey: BlockKey) -> bool {
    block_in_any_tag(
        host,
        bkey,
        &[
            "strikeforce:flammable",
            "minecraft:leaves",
            "minecraft:logs_that_burn",
            "minecraft:planks",
            "minecraft:wool",
            "minecraft:wool_carpets",
            "minecraft:wooden_fences",
            "minecraft:fence_gates",
            "minecraft:wooden_doors",
            "minecraft:wooden_trapdoors",
            "minecraft:wooden_slabs",
            "minecraft:wooden_stairs",
            "minecraft:flowers",
            "minecraft:tall_flowers",
            "minecraft:saplings",
            "minecraft:banners",
            "minecraft:beds",
            "minecraft:replaceable_by_trees",
        ],
    )
}

fn is_ignitable_space_at(host: &dyn ServerHost, level: LevelRef, p: [i32; 3]) -> bool {
    if let Some(bk) = level.block(host, p) {
        if block_in_any_tag(
            host,
            bk,
            &[
                "minecraft:air",
                "minecraft:replaceable",
                "minecraft:snow",
                "minecraft:flowers",
            ],
        ) {
            // Never replace water, lava, or existing fire blocks.
            if let Some(st) = level.block_state(host, p)
                && let Some(s) = host.block_state_string(st)
            {
                let base = s.split('[').next().unwrap_or(&s);
                return !matches!(
                    base,
                    "minecraft:water" | "minecraft:lava" | "minecraft:fire" | "minecraft:soul_fire"
                );
            }
            return true;
        }
    }
    if let Some(st) = level.block_state(host, p)
        && let Some(s) = host.block_state_string(st)
    {
        let base = s.split('[').next().unwrap_or(&s);
        return matches!(
            base,
            "minecraft:air"
                | "minecraft:cave_air"
                | "minecraft:void_air"
                | "minecraft:short_grass"
                | "minecraft:tall_grass"
                | "minecraft:fern"
                | "minecraft:large_fern"
                | "minecraft:dead_bush"
                | "minecraft:snow"
        );
    }
    false
}

fn is_solid_fire_support(host: &dyn ServerHost, level: LevelRef, p: [i32; 3]) -> bool {
    if is_ignitable_space_at(host, level, p) {
        return false;
    }
    if let Some(st) = level.block_state(host, p)
        && let Some(s) = host.block_state_string(st)
    {
        let base = s.split('[').next().unwrap_or(&s);
        return !matches!(
            base,
            "minecraft:water" | "minecraft:lava" | "minecraft:fire" | "minecraft:soul_fire"
        );
    }
    false
}

/// Safely place a real `minecraft:fire` block at `pos` (or ±1 Y on slopes),
/// replacing air/replaceable foliage directly above a solid non-fluid support block,
/// OR clinging to an adjacent `#strikeforce:flammable` block (such as hanging tree leaves!).
pub fn try_ignite_block(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) {
    let Some(fire_state) = cached_fire_state(host) else {
        return;
    };
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    // Try `pos`, `pos + (0,1,0)`, and `pos + (0,-1,0)` so uneven terrain / slopes ignite cleanly.
    for dy in [0, 1, -1] {
        let p = [pos[0], pos[1] + dy, pos[2]];
        let below = [p[0], p[1] - 1, p[2]];
        if is_ignitable_space_at(host, level, p) && is_solid_fire_support(host, level, below) {
            let _ = level.set_block(host, p, fire_state, flags);
            return;
        }
    }
}

/// Face-aware ignition used by Blaze incendiary rounds:
/// - On flammable blocks (detected via `#strikeforce:flammable` / `#minecraft:leaves` / wood / wool tags),
///   places real fire directly on the struck face (including side/underside of hanging tree canopies using
///   proper face-attached `minecraft:fire[...=true]` states!) or directly on top.
/// - On non-flammable blocks, ignites only if a solid floor face can support fire.
pub fn try_ignite_face(
    host: &mut dyn ServerHost,
    level: LevelRef,
    hit_block: [i32; 3],
    face: BlockFace,
    target_flammable: bool,
) -> bool {
    let flags = BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS;
    let face_offset_and_prop = |f: BlockFace| -> ([i32; 3], Option<&'static str>) {
        match f {
            BlockFace::Up => ([0, 1, 0], None),
            BlockFace::Down => ([0, -1, 0], Some("up")),
            BlockFace::North => ([0, 0, -1], Some("south")),
            BlockFace::South => ([0, 0, 1], Some("north")),
            BlockFace::East => ([1, 0, 0], Some("west")),
            BlockFace::West => ([-1, 0, 0], Some("east")),
            _ => ([0, 1, 0], None),
        }
    };

    if target_flammable {
        // Prefer the struck face first, then top (burns best!), then all remaining faces around the flammable block.
        let candidates = [
            face,
            BlockFace::Up,
            BlockFace::North,
            BlockFace::South,
            BlockFace::East,
            BlockFace::West,
            BlockFace::Down,
        ];
        for cand in candidates {
            let (off, attach_prop) = face_offset_and_prop(cand);
            let p = [
                hit_block[0] + off[0],
                hit_block[1] + off[1],
                hit_block[2] + off[2],
            ];
            if !is_ignitable_space_at(host, level, p) {
                continue;
            }
            let below = [p[0], p[1] - 1, p[2]];
            let state_opt = if is_solid_fire_support(host, level, below) || attach_prop.is_none() {
                cached_fire_state(host)
            } else if let Some(prop) = attach_prop {
                host.block_state_id(&format!("minecraft:fire[{prop}=true]"))
                    .or_else(|| cached_fire_state(host))
            } else {
                cached_fire_state(host)
            };
            if let Some(st) = state_opt {
                let _ = level.set_block(host, p, st, flags);
                return true;
            }
        }
        return false;
    }

    // Non-flammable surface: only ignite cleanly on top of a supporting block.
    let (off, _) = face_offset_and_prop(face);
    let adj = [
        hit_block[0] + off[0],
        hit_block[1] + off[1],
        hit_block[2] + off[2],
    ];
    let below = [adj[0], adj[1] - 1, adj[2]];
    if is_ignitable_space_at(host, level, adj)
        && is_solid_fire_support(host, level, below)
        && let Some(st) = cached_fire_state(host)
    {
        let _ = level.set_block(host, adj, st, flags);
        return true;
    }
    false
}

/// Step quadratic parabolic Molotov fire droplets: trail flames in mid-air and ignite real `minecraft:fire` blocks on impact!
fn tick_fire_arcs(
    host: &mut dyn ServerHost,
    flame_key: Option<ParticleKey>,
    smoke_key: Option<ParticleKey>,
) {
    let mut active = {
        let mut a = fire_arcs().lock().unwrap_or_else(|e| e.into_inner());
        if a.is_empty() {
            return;
        }
        std::mem::take(&mut *a)
    };
    let mut keep = Vec::with_capacity(active.len());
    for mut arc in active.drain(..) {
        arc.vel.y -= 0.052; // quadratic gravity arc
        let next = arc.pos + arc.vel;
        // Emit dense flame + smoke trail along the parabolic trajectory (2 substeps for smooth visual arc!)
        for frac in [0.35_f64, 0.85_f64] {
            let pt = arc.pos.lerp(next, frac);
            if let Some(fk) = flame_key {
                let p = ParticleOptions::simple(fk);
                arc.level.send_particles(
                    host,
                    &p,
                    None,
                    [pt.x, pt.y, pt.z],
                    [0.05, 0.05, 0.05],
                    0.015,
                    2,
                );
            }
        }
        if let Some(sk) = smoke_key {
            let p = ParticleOptions::simple(sk);
            arc.level.send_particles(
                host,
                &p,
                None,
                [arc.pos.x, arc.pos.y + 0.06, arc.pos.z],
                [0.04, 0.04, 0.04],
                0.01,
                1,
            );
        }
        if let Some(hit) = arc.level.clip(
            host,
            [arc.pos.x, arc.pos.y, arc.pos.z],
            [next.x, next.y, next.z],
            ClipBlock::Collider,
            ClipFluid::None,
        ) && !hit.miss
        {
            let bx = hit.location[0].floor() as i32;
            let by = (hit.location[1] + 0.05).floor() as i32;
            let bz = hit.location[2].floor() as i32;
            try_ignite_block(host, arc.level, [bx, by, bz]);
            if let Some(fk) = flame_key {
                let p = ParticleOptions::simple(fk);
                arc.level.send_particles(
                    host,
                    &p,
                    None,
                    [hit.location[0], hit.location[1] + 0.12, hit.location[2]],
                    [0.25, 0.15, 0.25],
                    0.04,
                    6,
                );
            }
            continue;
        }
        arc.pos = next;
        if arc.ticks_left > 1 {
            arc.ticks_left -= 1;
            keep.push(arc);
        }
    }
    if !keep.is_empty() {
        let mut a = fire_arcs().lock().unwrap_or_else(|e| e.into_inner());
        a.extend(keep);
    }
}

fn tick_effect_zones(
    host: &mut dyn ServerHost,
    smoke_key: Option<ParticleKey>,
    campfire_smoke_key: Option<ParticleKey>,
    cloud_key: Option<ParticleKey>,
    flame_key: Option<ParticleKey>,
    crit_key: Option<ParticleKey>,
    dragon_breath_key: Option<ParticleKey>,
    decoy_sound_chan: Option<&ToClient<Vec<u8>>>,
) {
    let mut active = {
        let mut z = zones().lock().unwrap_or_else(|e| e.into_inner());
        if z.is_empty() {
            return;
        }
        std::mem::take(&mut *z)
    };

    let mut keep = Vec::with_capacity(active.len());
    for mut zone in active.drain(..) {
        let at = [zone.pos.x, zone.pos.y, zone.pos.z];
        match zone.kind {
            EffectZoneKind::SmokeCloud => {
                // Combine giant 3D volumetric puffs (`world_drawn.rs`) WITH dense large Minecraft
                // `campfire_signal_smoke` & `cloud` particles so you truly cannot see through the smoke!
                if zone.ticks_left % 3 == 0 {
                    if let Some(csk) = campfire_smoke_key.or(smoke_key) {
                        let p = ParticleOptions::simple(csk);
                        zone.level.send_particles(
                            host,
                            &p,
                            None,
                            [at[0], at[1] + 1.25, at[2]],
                            [3.1, 1.35, 3.1],
                            0.003,
                            14,
                        );
                    }
                    if let Some(clk) = cloud_key {
                        let p = ParticleOptions::simple(clk);
                        zone.level.send_particles(
                            host,
                            &p,
                            None,
                            [at[0], at[1] + 1.35, at[2]],
                            [3.2, 1.45, 3.2],
                            0.008,
                            18,
                        );
                    }
                }
            }
            EffectZoneKind::DecoyBurst => {
                if zone.next_burst_tick == 0 {
                    // Broadcast REAL TaC gunshot audio to nearby online players in the same level (O(players) instead of 96³ entity scan!).
                    if let Some(chan) = decoy_sound_chan {
                        let mut payload = Vec::with_capacity(14);
                        payload.extend_from_slice(&(at[0] as f32).to_le_bytes());
                        payload.extend_from_slice(&(at[1] as f32).to_le_bytes());
                        payload.extend_from_slice(&(at[2] as f32).to_le_bytes());
                        payload.extend_from_slice(&zone.burst_seq.to_le_bytes());
                        let players = host.players().server_players();
                        for player in players {
                            let ent = player.entity();
                            if ent.level(host) != Some(zone.level) {
                                continue;
                            }
                            if let Some(ppos) = ent.position(host) {
                                let dsq = (ppos[0] - at[0]).powi(2)
                                    + (ppos[1] - at[1]).powi(2)
                                    + (ppos[2] - at[2]).powi(2);
                                if dsq <= 48.0 * 48.0 {
                                    let _ = chan.send(host, player, &payload);
                                }
                            }
                        }
                    } else {
                        let pitch = 0.78 + ((zone.burst_seq % 4) as f32) * 0.08;
                        zone.level.play_sound(
                            host,
                            "minecraft:entity.firework_rocket.blast",
                            at,
                            SoundSource::Players,
                            1.85,
                            pitch,
                        );
                    }
                    if let Some(ck) = crit_key {
                        let p = ParticleOptions::simple(ck);
                        zone.level.send_particles(
                            host,
                            &p,
                            None,
                            [at[0], at[1] + 0.15, at[2]],
                            [0.18, 0.18, 0.18],
                            0.18,
                            6,
                        );
                    }
                    if let Some(sk) = smoke_key {
                        let p = ParticleOptions::simple(sk);
                        zone.level.send_particles(
                            host,
                            &p,
                            None,
                            [at[0], at[1] + 0.18, at[2]],
                            [0.12, 0.12, 0.12],
                            0.03,
                            4,
                        );
                    }
                    zone.burst_seq = zone.burst_seq.wrapping_add(1);
                    // Mimic realistic 3-round tactical rifle bursts with natural pauses in between
                    zone.next_burst_tick = if zone.burst_seq % 3 == 0 { 22 } else { 3 };
                } else {
                    zone.next_burst_tick -= 1;
                }
                if zone.ticks_left == 1 {
                    // CS:GO Decoy ends with a small pop!
                    zone.level.play_sound(
                        host,
                        "minecraft:entity.generic.explode",
                        at,
                        SoundSource::Blocks,
                        0.7,
                        1.5,
                    );
                    if let Some(sk) = smoke_key {
                        let p = ParticleOptions::simple(sk);
                        zone.level
                            .send_particles(host, &p, None, at, [0.4, 0.3, 0.4], 0.08, 12);
                    }
                }
            }
            EffectZoneKind::MolotovFire => {
                if zone.ticks_left % 2 == 0 {
                    if let Some(fk) = flame_key {
                        let p = ParticleOptions::simple(fk);
                        zone.level.send_particles(
                            host,
                            &p,
                            None,
                            [at[0], at[1] + 0.25, at[2]],
                            [2.35, 0.35, 2.35],
                            0.02,
                            24,
                        );
                    }
                    if let Some(sk) = smoke_key {
                        let p = ParticleOptions::simple(sk);
                        zone.level.send_particles(
                            host,
                            &p,
                            None,
                            [at[0], at[1] + 0.75, at[2]],
                            [2.1, 0.55, 2.1],
                            0.02,
                            10,
                        );
                    }
                }
                // Crackling fire audio every second
                if zone.ticks_left % 20 == 0 {
                    zone.level.play_sound(
                        host,
                        "minecraft:block.fire.ambient",
                        at,
                        SoundSource::Blocks,
                        1.2,
                        0.95,
                    );
                }
                // Burn living entities standing inside the fire pool (LOS-checked so walls block fire!)
                if zone.ticks_left % 6 == 0 {
                    let radius = 3.2_f64;
                    let min = [at[0] - radius, at[1] - 0.8, at[2] - radius];
                    let max = [at[0] + radius, at[1] + 2.2, at[2] + radius];
                    let origin = [at[0], at[1] + 0.35, at[2]];
                    for ent in zone.level.entities_in(host, min, max).unwrap_or_default() {
                        let Some(pos) = ent.position(host) else {
                            continue;
                        };
                        let dx = pos[0] - at[0];
                        let dz = pos[2] - at[2];
                        if (dx * dx + dz * dz).sqrt() <= radius
                            && host.living(ent).is_some()
                            && has_line_of_sight(host, zone.level, origin, [pos[0], pos[1] + 0.5, pos[2]])
                        {
                            let _ = ent.hurt(
                                host,
                                "minecraft:in_fire",
                                2.2,
                                Some(zone.thrower),
                                Some(zone.thrower),
                            );
                        }
                    }
                }
            }
            EffectZoneKind::DragonsBreathCloud => {
                if zone.ticks_left % 2 == 0
                    && let Some(dk) = dragon_breath_key
                {
                    let p = ParticleOptions::simple(dk);
                    zone.level.send_particles(
                        host,
                        &p,
                        None,
                        [at[0], at[1] + 0.25, at[2]],
                        [1.35, 0.35, 1.35],
                        0.02,
                        14,
                    );
                }
                if zone.ticks_left % 10 == 0 {
                    let radius = 2.4_f64;
                    let min = [at[0] - radius, at[1] - 0.6, at[2] - radius];
                    let max = [at[0] + radius, at[1] + 2.0, at[2] + radius];
                    for ent in zone.level.entities_in(host, min, max).unwrap_or_default() {
                        if host.living(ent).is_some()
                            && let Some(pos) = ent.position(host)
                        {
                            let dx = pos[0] - at[0];
                            let dz = pos[2] - at[2];
                            if (dx * dx + dz * dz).sqrt() <= radius {
                                let _ = ent.hurt(
                                    host,
                                    "minecraft:dragon_breath",
                                    2.5,
                                    Some(zone.thrower),
                                    Some(zone.thrower),
                                );
                            }
                        }
                    }
                }
            }
        }

        if zone.ticks_left > 1 {
            zone.ticks_left -= 1;
            keep.push(zone);
        }
    }

    if !keep.is_empty() {
        let mut z = zones().lock().unwrap_or_else(|e| e.into_inner());
        z.extend(keep);
    }
}
