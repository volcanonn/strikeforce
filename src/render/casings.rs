//! World-space ejected brass casings and shotgun shells with bounce & settle physics.

use glam::{DVec3, Mat4, Vec3};

use crate::pack::weapon::{AttachmentStats, GunDef};
use crate::render::animator::ProceduralMotion;

/// A live world-space ejected brass casing / shotgun shell simulated smoothly at frame rate.
#[derive(Clone, Debug)]
pub struct WorldCasing {
    pub world_pos: DVec3,
    pub vel: Vec3,
    pub rot: Vec3,
    pub ang_vel: Vec3,
    pub floor_y: f64,
    pub age: f32,
    pub is_shotgun: bool,
}

/// Spawn one ejected 3D brass casing / red shotgun shell at the weapon's real ejection port in world space.
#[allow(clippy::too_many_arguments)]
pub fn spawn_world_casing(
    casings: &mut Vec<WorldCasing>,
    eject_seq: &mut u32,
    gun: &GunDef,
    motion: &ProceduralMotion,
    att_stats: AttachmentStats,
    ejection_port_local: Vec3,
    cam_pos: [f64; 3],
    cam_eye_height: f32,
    cam_yaw_deg: f32,
    cam_pitch_deg: f32,
) {
    *eject_seq = eject_seq.wrapping_add(1);
    let seed = eject_seq.wrapping_mul(2654435761);
    let r0 = ((seed & 0xFF) as f32 / 255.0) - 0.5;
    let r1 = (((seed >> 8) & 0xFF) as f32 / 255.0) - 0.5;

    let (cam_right, cam_up, cam_forward) = crate::math::camera_basis(cam_yaw_deg, cam_pitch_deg);
    let cam_eye = crate::math::camera_eye(cam_pos, cam_eye_height);

    let trans = motion.viewmodel_translation(gun, att_stats);
    let hip_only = 1.0 - motion.smooth_ads();
    let rot_deg = motion.viewmodel_rotation_deg(att_stats);
    let base_rot = Mat4::from_euler(
        glam::EulerRot::YXZ,
        (rot_deg.y + gun.ads.fp_rotation.y * hip_only).to_radians(),
        (rot_deg.x + gun.ads.fp_rotation.x * hip_only).to_radians(),
        (rot_deg.z + gun.ads.fp_rotation.z * hip_only).to_radians(),
    );
    let ep = base_rot.transform_vector3(ejection_port_local * (gun.ads.fp_scale * 0.65));
    // Spawn right at the visible breech/ejection window slightly forward along `-Z` so you clearly see
    // each brass casing / red shotgun shell pop up and arc out to the right!
    let port_view = trans + ep + base_rot.transform_vector3(Vec3::new(-0.01, -0.015, -0.14));
    let port_world = crate::math::view_to_world(port_view, cam_right, cam_up, cam_forward, cam_eye);

    let eject_vel = cam_right * (1.85 + r0 * 0.45)
        + cam_up * (1.35 + r1 * 0.30)
        + cam_forward * (0.45 + r0 * 0.20);
    if casings.len() >= 24 {
        casings.remove(0);
    }
    casings.push(WorldCasing {
        world_pos: port_world,
        vel: eject_vel,
        rot: Vec3::new(r0 * 3.0, r1 * 3.0, 0.0),
        ang_vel: Vec3::new(18.0 + r0 * 8.0, 14.0 + r1 * 8.0, 24.0),
        floor_y: -1000.0,
        age: 0.0,
        is_shotgun: gun.category == "shotgun",
    });
}

/// Advance world-space casing physics & lifetime (always runs even after unequipping a gun!).
pub fn step_world_casings(casings: &mut Vec<WorldCasing>, step_dt: f32) {
    if step_dt <= 0.0 || casings.is_empty() {
        return;
    }
    for c in casings.iter_mut() {
        c.age += step_dt;
        if c.world_pos.y > c.floor_y || c.vel.y > 0.0 {
            c.vel.y -= 9.8 * step_dt;
            c.world_pos += DVec3::new(
                (c.vel.x * step_dt) as f64,
                (c.vel.y * step_dt) as f64,
                (c.vel.z * step_dt) as f64,
            );
            c.rot += c.ang_vel * step_dt;
            if c.world_pos.y <= c.floor_y {
                c.world_pos.y = c.floor_y;
                if c.vel.y.abs() > 0.7 {
                    c.vel.y = -c.vel.y * 0.32;
                    c.vel.x *= 0.45;
                    c.vel.z *= 0.45;
                    c.ang_vel *= 0.35;
                } else {
                    c.vel = Vec3::ZERO;
                    c.ang_vel = Vec3::ZERO;
                    c.rot.x = 0.0;
                }
            }
        }
    }
    casings.retain(|c| c.age < 2.6);
}
