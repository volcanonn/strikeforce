//! Native Horizon tactical gear & world blocks:
//! - `blocks`: **Ammo Box (`strikeforce:ammo_box`)** and **Gun Workbench (`strikeforce:gun_workbench`)**.
//! - `throwables`: **CS:GO Throwables (`frag_grenade`, `stun_grenade`, `smoke_grenade`, `decoy_grenade`, `molotov`)**
//!   with gravity + face-normal bounce physics, LOS-occluded shrapnel & flashbang, dense smoke cloud,
//!   fake gunshot decoy, burning fire pool, and multiplayer-synced 3D world FX.

mod blocks;
mod throwables;

use std::sync::{Mutex, OnceLock};

pub use blocks::{use_ammo_box, use_gun_workbench};
pub use throwables::{
    block_in_any_tag, is_block_flammable, is_ray_through_smoke, spawn_dragons_breath_cloud,
    throw_grenade, tick_grenades, try_ignite_block, try_ignite_face,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrenadeKind {
    Frag = 0,
    Stun = 1,
    Smoke = 2,
    Decoy = 3,
    Molotov = 4,
}

impl GrenadeKind {
    pub const ALL: [GrenadeKind; 5] = [
        GrenadeKind::Frag,
        GrenadeKind::Stun,
        GrenadeKind::Smoke,
        GrenadeKind::Decoy,
        GrenadeKind::Molotov,
    ];

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn item_id(self) -> &'static str {
        match self {
            GrenadeKind::Frag => "strikeforce:frag_grenade",
            GrenadeKind::Stun => "strikeforce:stun_grenade",
            GrenadeKind::Smoke => "strikeforce:smoke_grenade",
            GrenadeKind::Decoy => "strikeforce:decoy_grenade",
            GrenadeKind::Molotov => "strikeforce:molotov",
        }
    }

    pub fn item_name(self) -> &'static str {
        match self {
            GrenadeKind::Frag => "frag_grenade",
            GrenadeKind::Stun => "stun_grenade",
            GrenadeKind::Smoke => "smoke_grenade",
            GrenadeKind::Decoy => "decoy_grenade",
            GrenadeKind::Molotov => "molotov",
        }
    }
}

/// Client-side synced world FX caches (populated via `WORLD_FX_CHANNEL` so both singleplayer
/// AND dedicated multiplayer servers render 3D flying grenades and CS:GO smoke domes!).
static CLIENT_WORLD_GRENADES: OnceLock<Mutex<Vec<([f64; 3], [f32; 3], u8)>>> = OnceLock::new();
static CLIENT_SMOKE_CLOUDS: OnceLock<Mutex<Vec<([f64; 3], f32, f32)>>> = OnceLock::new();

fn client_grenades() -> &'static Mutex<Vec<([f64; 3], [f32; 3], u8)>> {
    CLIENT_WORLD_GRENADES.get_or_init(|| Mutex::new(Vec::new()))
}

fn client_smokes() -> &'static Mutex<Vec<([f64; 3], f32, f32)>> {
    CLIENT_SMOKE_CLOUDS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Clear client-side synced world FX (called on disconnect/world switch).
pub fn clear_client_world_fx() {
    client_grenades()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    client_smokes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Apply a server-synced `strikeforce:world_fx` binary snapshot on the client.
pub fn apply_world_fx_packet(bytes: &[u8]) {
    if bytes.is_empty() {
        clear_client_world_fx();
        return;
    }
    let mut off = 0usize;
    let g_count = bytes[off] as usize;
    off += 1;
    let mut grens = Vec::with_capacity(g_count);
    for _ in 0..g_count {
        if off + 25 > bytes.len() {
            break;
        }
        let x = f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as f64;
        let y = f32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as f64;
        let z = f32::from_le_bytes(bytes[off + 8..off + 12].try_into().unwrap()) as f64;
        let rx = f32::from_le_bytes(bytes[off + 12..off + 16].try_into().unwrap());
        let ry = f32::from_le_bytes(bytes[off + 16..off + 20].try_into().unwrap());
        let rz = f32::from_le_bytes(bytes[off + 20..off + 24].try_into().unwrap());
        let kind = bytes[off + 24];
        off += 25;
        grens.push(([x, y, z], [rx, ry, rz], kind));
    }
    let mut smokes = Vec::new();
    if off < bytes.len() {
        let s_count = bytes[off] as usize;
        off += 1;
        smokes.reserve(s_count);
        for _ in 0..s_count {
            if off + 20 > bytes.len() {
                break;
            }
            let x = f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as f64;
            let y = f32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as f64;
            let z = f32::from_le_bytes(bytes[off + 8..off + 12].try_into().unwrap()) as f64;
            let age_s = f32::from_le_bytes(bytes[off + 12..off + 16].try_into().unwrap());
            let max_s = f32::from_le_bytes(bytes[off + 16..off + 20].try_into().unwrap());
            off += 20;
            smokes.push(([x, y, z], age_s, max_s));
        }
    }
    *client_grenades().lock().unwrap_or_else(|e| e.into_inner()) = grens;
    *client_smokes().lock().unwrap_or_else(|e| e.into_inner()) = smokes;
}

/// Fast line-of-sight occlusion check between two world points (blocks through solid walls).

/// Fast check used by `render_needs` to keep world depth active when 3D grenades exist.
pub fn has_active_grenades() -> bool {
    !client_grenades()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// Fast check used by `render_needs` when custom large 3D CS:GO smoke clouds are active.
pub fn has_active_smoke_clouds() -> bool {
    !client_smokes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// Snapshot active CS:GO smoke clouds `(world_pos, age_secs, max_secs)` for `world_drawn.rs`.
pub fn snapshot_smoke_clouds() -> Vec<([f64; 3], f32, f32)> {
    client_smokes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Snapshot active 3D thrown grenades `(world_pos, euler_rot, kind_u8)` for `world_drawn.rs`.
/// `kind_u8`: 0=Frag, 1=Stun, 2=Smoke, 3=Decoy, 4=Molotov.
pub fn snapshot_world_grenades() -> Vec<([f64; 3], [f32; 3], u8)> {
    client_grenades()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}
