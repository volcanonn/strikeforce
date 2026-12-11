//! 3D attachment subpart filtering, standalone optic mounting, laser diode alignment,
//! and live attachment-station menu key navigation.

use std::sync::Arc;

use glam::{Mat4, Vec3};

use crate::gameplay::{PendingAction, TacticalWeaponState};
use crate::pack::GunpackRegistry;
use crate::pack::model::ModelGeometry;
use crate::pack::weapon::{AttachmentDef, AttachmentStats, GunDef};
use crate::render::animator::AnimationPlayer;

/// Output of resolving 3D subparts, skin swap, mounted optic, and laser diode mount for one frame.
pub struct ResolvedAttachments3D {
    pub body_model: Arc<ModelGeometry>,
    pub body_mesh_slot: u16,
    pub gltf_body_delta: Mat4,
    pub parts: Vec<(u16, Arc<ModelGeometry>, Mat4)>,
    pub mounted_optic: Option<(u16, Arc<ModelGeometry>, Mat4)>,
    pub optic_dot_mat: Option<Mat4>,
    pub optic_ads_y_lift: f32,
    pub laser_mount_mat: Option<Mat4>,
}

/// Resolve visible 3D weapon parts, 3D gunskin swap, standalone mounted optic transform + ADS lift,
/// and animated laser diode aperture transform for the current frame.
#[allow(clippy::too_many_arguments)]
pub fn resolve_attachments_3d(
    reg: &GunpackRegistry,
    gun: &GunDef,
    base_model: &Arc<ModelGeometry>,
    part_models: &[(String, Arc<ModelGeometry>)],
    tactical: &TacticalWeaponState,
    animator: &AnimationPlayer,
    att: AttachmentStats,
    smooth_ads: f32,
    bolt_cycle_shift: f32,
    break_barrel_open: f32,
) -> ResolvedAttachments3D {
    let mut active_parts: Vec<&str> = Vec::new();
    let mut hidden_parts: Vec<&str> = Vec::new();
    let mut active_optic: Option<(u16, &AttachmentDef)> = None;
    let mut active_skin: Option<&str> = None;

    for att_id in &tactical.equipped_attachments {
        if let Some(def) = reg.attachments.get(att_id) {
            for pm in def.part_models.iter() {
                if part_models.iter().any(|(pname, _)| pname == pm) {
                    active_parts.push(pm.as_str());
                }
            }
            if let Some(rep) = def.replaces_part.as_deref() {
                hidden_parts.push(rep);
            }
            if def.optic_model.is_some() {
                let slot_idx = reg
                    .attachment_order
                    .iter()
                    .position(|id| id == att_id)
                    .unwrap_or(0) as u16
                    + 1;
                active_optic = Some((slot_idx, def));
            }
            if let Some(sp) = def.skin_part.as_deref() {
                active_skin = Some(sp);
            }
        }
    }

    // Swap primary body mesh if a 3D gunskin is equipped and present on this gun.
    let mut body_model = Arc::clone(base_model);
    let mut body_mesh_slot: u16 = 0;
    if let Some(skin_key) = active_skin
        && let Some((idx, (_, skin_geo))) = part_models
            .iter()
            .enumerate()
            .find(|(_, (pname, _))| pname == skin_key)
    {
        body_model = Arc::clone(skin_geo);
        body_mesh_slot = 1000 + (idx as u16);
    }

    // Hide 3D magazine sub-models whenever NO magazine is inserted (unless mid-reload animation!).
    let show_mag_3d = tactical.inserted_mag.is_some()
        || matches!(
            tactical.action,
            PendingAction::TacticalReload | PendingAction::SpeedReload
        );
    let gltf_body_delta = animator.gltf_part_delta("body");
    let parts: Vec<(u16, Arc<ModelGeometry>, Mat4)> = part_models
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| {
            let n = name.as_str();
            if n.starts_with("skin_") || n == "laser_ir" || n == "laser_basic" {
                return false;
            }
            if matches!(
                n,
                "bolt"
                    | "bolt_handle"
                    | "bolt_tail"
                    | "slide"
                    | "slide_light"
                    | "pump"
                    | "barrel"
                    | "hammer"
                    | "handle"
                    | "handle_extra"
                    | "pull"
                    | "cap"
                    | "bipod"
                    | "release"
                    | "rotate"
                    | "bullet_chain_cover"
            ) {
                true
            } else if matches!(n, "mag_standard" | "mag" | "bullet_chain") {
                show_mag_3d && !hidden_parts.contains(&n)
            } else if matches!(n, "mag_extended" | "mag_drum") {
                show_mag_3d && active_parts.contains(&n)
            } else if matches!(n, "sight" | "sight_light" | "carry" | "scope_default") {
                active_optic.is_none() && !hidden_parts.contains(&n)
            } else if matches!(n, "sight_folded" | "sight_folded_light") {
                active_optic.is_some()
            } else if matches!(
                n,
                "barrel_standard"
                    | "hand_guard_default"
                    | "muzzle_default"
                    | "stock_default"
                    | "grip_rail_cover"
                    | "side_rail_cover"
                    | "top_rail_cover"
                    | "rail_cover_under"
            ) {
                !hidden_parts.contains(&n)
            } else if n == "rail_scope" {
                active_parts.contains(&n) || gun.ads.keep_rail_with_iron_sight
            } else if matches!(n, "bullet" | "rocket") {
                tactical.chambered || show_mag_3d
            } else {
                active_parts.contains(&n)
            }
        })
        .map(|(part_idx, (name, geo))| {
            let mut delta = animator.gltf_part_delta(name);
            if delta == Mat4::IDENTITY {
                delta = gltf_body_delta;
            }
            if tactical.jam.is_jammed() && (name == "bolt" || name == "slide") {
                delta = delta * Mat4::from_translation(Vec3::new(0.0, 0.0, 0.12));
            } else if bolt_cycle_shift > 0.001
                && (name == "bolt" || name == "slide" || name == "pump")
            {
                delta = delta * Mat4::from_translation(Vec3::new(0.0, 0.0, bolt_cycle_shift));
            } else if break_barrel_open > 0.001 && name == "barrel" {
                let hinge = Vec3::new(0.5, 0.55, 0.72);
                delta = delta
                    * Mat4::from_translation(hinge)
                    * Mat4::from_rotation_x(-break_barrel_open * 0.62)
                    * Mat4::from_translation(-hinge);
            }
            ((part_idx + 1) as u16, Arc::clone(geo), delta)
        })
        .collect();

    // Mount standalone 3D optic flush onto `gun.ads.scope_mount` using zero-copy `Arc` + cached Z-center.
    let mut optic_dot_mat: Option<Mat4> = None;
    let mut optic_ads_y_lift: f32 = 0.0;
    let mounted_optic = if let (Some((optic_slot, opt_def)), Some(sm)) =
        (active_optic, gun.ads.scope_mount)
        && let Some(optic_path) = opt_def.optic_model.as_deref()
        && let Some(opt_geo) = reg.load_standalone_model(gun.pack_index, optic_path)
    {
        let ry_rad = opt_def.optic_rot_y_deg.to_radians();
        let rot_mat = Mat4::from_rotation_y(ry_rad);
        let cx = 8.0_f32;
        let cz = reg.optic_rotated_z_center(
            gun.pack_index,
            optic_path,
            opt_def.optic_rot_y_deg,
            &opt_geo,
        );
        let sc = (if sm[3] > 0.0 { sm[3] } else { 1.0 }) * opt_def.optic_scale;
        let rail_y = opt_def.optic_rail_y;
        let win_y = opt_def.optic_window_y;
        let rot_around_center = Mat4::from_translation(Vec3::splat(0.5))
            * rot_mat
            * Mat4::from_translation(Vec3::splat(-0.5));
        let mount_t = Mat4::from_translation(Vec3::new(
            (8.0 + sm[0]) / 16.0,
            sm[1] / 16.0,
            (8.0 + sm[2]) / 16.0,
        )) * Mat4::from_scale(Vec3::splat(sc))
            * Mat4::from_translation(Vec3::new(-cx / 16.0, -rail_y / 16.0, -cz / 16.0))
            * rot_around_center;

        let dot_y_texels = sm[1] + (win_y - rail_y) * sc;
        let dot_pos_01 = Vec3::new(
            (8.0 + sm[0]) / 16.0,
            dot_y_texels / 16.0 + att.reticle_y_offset,
            (8.0 + sm[2]) / 16.0,
        );
        optic_dot_mat = Some(gltf_body_delta * Mat4::from_translation(dot_pos_01));

        let fp_sy = if gun.ads.fp_scale.y > 0.01 {
            gun.ads.fp_scale.y
        } else {
            1.0
        };
        let dot_y_centered = dot_pos_01.y - 0.5;
        let desired_ads_y = -dot_y_centered * (fp_sy * 0.65);
        optic_ads_y_lift = (desired_ads_y - gun.ads.ads_offset.y) * smooth_ads;

        Some((optic_slot, opt_geo, gltf_body_delta * mount_t))
    } else {
        None
    };

    // Compute exact animated laser diode transform in `center_shift` (`0..1`) space so the laser beam
    // ALWAYS originates from the mounted laser lens and rotates with the gun during reload & inspect!
    let laser_mount_mat = if att.laser_color.is_some() {
        let mut found: Option<Mat4> = None;
        for pass in 0..2 {
            for (pname, pgeo) in part_models {
                let is_beam_ref = pname == "laser_ir" || pname == "laser_basic";
                let is_device = pname.contains("laser") && !is_beam_ref;
                let want = if pass == 0 { is_beam_ref } else { is_device };
                if want && active_parts.contains(&pname.as_str()) && !pgeo.cuboids.is_empty() {
                    let mut min = Vec3::splat(f32::INFINITY);
                    let mut max = Vec3::splat(f32::NEG_INFINITY);
                    for c in pgeo.cuboids.iter() {
                        min = min.min(c.from.min(c.to));
                        max = max.max(c.from.max(c.to));
                    }
                    if min.x.is_finite() {
                        let dx = (min.x + max.x) * 0.5 / 16.0;
                        let dy = (min.y + max.y) * 0.5 / 16.0;
                        let dz = if is_beam_ref { max.z } else { min.z } / 16.0;
                        let mut ldelta = animator.gltf_part_delta(pname);
                        if ldelta == Mat4::IDENTITY {
                            ldelta = gltf_body_delta;
                        }
                        found = Some(ldelta * Mat4::from_translation(Vec3::new(dx, dy, dz)));
                        break;
                    }
                }
            }
            if found.is_some() {
                break;
            }
        }
        found.or_else(|| {
            let dx = 0.56;
            let dy = (gun.ads.muzzle_offset.y / 16.0).clamp(0.3, 0.8);
            let dz = (gun.ads.muzzle_offset.z / 16.0).clamp(-1.0, 0.2) + 0.35;
            Some(gltf_body_delta * Mat4::from_translation(Vec3::new(dx, dy, dz)))
        })
    } else {
        None
    };

    ResolvedAttachments3D {
        body_model,
        body_mesh_slot,
        gltf_body_delta,
        parts,
        mounted_optic,
        optic_dot_mat,
        optic_ads_y_lift,
        laser_mount_mat,
    }
}
