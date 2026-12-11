//! Shared 3D camera-basis and look-vector math matching Minecraft / Horizon's yaw & pitch convention.

use glam::{DVec3, Vec3};

/// Unit look direction in world space (`DVec3`) for Minecraft yaw & pitch in degrees.
#[inline]
pub fn camera_look_dir(yaw_deg: f32, pitch_deg: f32) -> DVec3 {
    let yaw = (yaw_deg as f64).to_radians();
    let pitch = (pitch_deg as f64).to_radians();
    let cp = pitch.cos();
    DVec3::new(-yaw.sin() * cp, -pitch.sin(), yaw.cos() * cp).normalize()
}

/// Orthonormal world-space camera basis `(right, up, forward)` in `Vec3` for Minecraft yaw & pitch.
#[inline]
pub fn camera_basis(yaw_deg: f32, pitch_deg: f32) -> (Vec3, Vec3, Vec3) {
    let yaw_rad = yaw_deg.to_radians();
    let pitch_rad = pitch_deg.to_radians();
    let cp = pitch_rad.cos();
    let forward = Vec3::new(-yaw_rad.sin() * cp, -pitch_rad.sin(), yaw_rad.cos() * cp)
        .normalize_or_zero();
    let up_ref = if forward.y.abs() > 0.96 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let right = forward.cross(up_ref).normalize_or_zero();
    let up = right.cross(forward).normalize_or_zero();
    (right, up, forward)
}

/// Same as `camera_basis`, returned as primitive `[f32; 3]` arrays for cross-crate mixin boundaries.
#[inline]
pub fn camera_basis_arrays(yaw_deg: f32, pitch_deg: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let (r, u, f) = camera_basis(yaw_deg, pitch_deg);
    (r.to_array(), u.to_array(), f.to_array())
}

/// Eye position in world space from Horizon's `Camera.position` (which is already at eye level!).
#[inline]
pub fn camera_eye(pos: [f64; 3], _eye_height: f32) -> DVec3 {
    DVec3::new(pos[0], pos[1], pos[2])
}

/// Transform a first-person view-space vector (`+X` right, `+Y` up, `-Z` forward) into world space.
#[inline]
pub fn view_to_world(v: Vec3, right: Vec3, up: Vec3, forward: Vec3, eye: DVec3) -> DVec3 {
    let w = right * v.x + up * v.y - forward * v.z;
    eye + DVec3::new(w.x as f64, w.y as f64, w.z as f64)
}
