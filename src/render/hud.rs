//! Minimalist, always-visible Ready or Not magazine & chamber HUD (`render_gui_post`).
//!
//! - Zero gray box background—just crisp floating magazine fill icons + upright chambered
//!   bullet/casing icon in the bottom-right.
//! - When jammed: tints all ammo/mag icons dark red and displays a bold orange `JAMMED` alert.
//! - Dynamic hipfire crosshair that fades out completely while aiming down sights.
//! - Pressing `[C]` (Mag Check) briefly reveals the tactile weight estimate above the mag icons.

use mod_api::DrawContext;

use crate::gameplay::ammo::BulletType;
use crate::gameplay::kill_feed::{
    KillFeedEntry, MOD_BLAZE, MOD_EXPLOSIVE, MOD_FLASHED, MOD_HEADSHOT, MOD_NOSCOPE,
    MOD_THROUGH_SMOKE, MOD_WALLBANG,
};
use crate::gameplay::{PendingAction, TacticalWeaponState};
use crate::pack::GunpackRegistry;
use crate::pack::weapon::{FeedMode, FireMode, GunDef};

const MAG_OUTLINE: u32 = 0xAA0C_0F14;
const MAG_EMPTY_BG: u32 = 0x5518_1C22;
const TEXT_MAIN: u32 = 0xFFF0_F4F8;
const TEXT_DIM: u32 = 0xCCAE_B8C4;
const ACCENT_GREEN: u32 = 0xEE58_D66D;
const ACCENT_AMBER: u32 = 0xEEFF_B428;
const ACCENT_RED: u32 = 0xEEFF_4B40;
const JAM_DARK_RED: u32 = 0xFF8A_1616;
const JAM_DARK_RED_DIM: u32 = 0xFF54_0E0E;
const JAM_ORANGE: u32 = 0xFFFF_8C1A;

/// Render the CS:GO-style blinding white flashbang screen overlay (fades smoothly over ~3.5 s).
pub fn draw_flashbang_overlay(draw: &mut dyn DrawContext, alpha: f32) {
    if alpha <= 0.005 {
        return;
    }
    let [sw, sh] = draw.size();
    let a = ((alpha.clamp(0.0, 1.0) * 255.0).round() as u32) << 24;
    draw.fill([0.0, 0.0, sw, sh], a | 0x00FF_FFFF);
}

/// Render tactical green-phosphor Night Vision Goggles / IR Optic overlay with subtle phosphor scanlines.
pub fn draw_nvg_overlay(draw: &mut dyn DrawContext, ir_optic_scoped: bool) {
    let [sw, sh] = draw.size();
    if sw < 100.0 || sh < 100.0 {
        return;
    }
    // Crisp green-phosphor tint over the viewport (slightly stronger inside an IR scope).
    let tint = if ir_optic_scoped {
        0x4418_E858
    } else {
        0x3214_D84C
    };
    draw.fill([0.0, 0.0, sw, sh], tint);
    // Subtle phosphor scanlines every 4 GUI pixels for authentic Gen-3 NVG feel.
    let mut y = 0.0_f32;
    while y < sh {
        draw.fill([0.0, y, sw, 1.0], 0x1600_1808);
        y += 4.0;
    }
    let label = if ir_optic_scoped { "IR OPTIC" } else { "NVG ACTIVE" };
    draw.text(label, [12.0, 10.0], 0xEE58_FF88, true);
}

/// Draw the minimal Tactical Plate Carrier integrity bar (configurable plate count & HP per plate) in bottom-left HUD.
pub fn draw_plate_carrier_hud(
    draw: &mut dyn DrawContext,
    plate_hp: u16,
    max_hp: u16,
    max_plates: u8,
    hp_per_plate: u16,
) {
    let [sw, sh] = draw.size();
    if sw < 100.0 || sh < 100.0 || max_hp == 0 {
        return;
    }
    let count = (max_plates as u16).clamp(1, 6);
    let per_plate = hp_per_plate.max(1);
    let base_x = 14.0_f32;
    let base_y = sh - 22.0;
    let bar_w = if count <= 3 { 34.0_f32 } else { 22.0_f32 };
    let bar_h = 6.0_f32;
    let gap = 4.0_f32;
    draw.text("PLATES", [base_x, base_y - 11.0], 0xDD88_C8FF, true);
    for idx in 0..count {
        let x = base_x + (idx as f32) * (bar_w + gap);
        let lo = idx.saturating_mul(per_plate);
        let fill_hp = plate_hp.saturating_sub(lo).min(per_plate);
        let frac = (fill_hp as f32) / (per_plate as f32);
        draw.fill([x - 1.0, base_y - 1.0, bar_w + 2.0, bar_h + 2.0], MAG_OUTLINE);
        draw.fill([x, base_y, bar_w, bar_h], MAG_EMPTY_BG);
        if frac > 0.0 {
            let col = if frac > 0.5 {
                0xEE4A_B8FF
            } else {
                0xEEFF_B428
            };
            draw.fill([x, base_y, bar_w * frac, bar_h], col);
        }
    }
}

/// Render subtle CS:GO / tactical combat edge vignettes for enemy near-miss suppression (dark edges)
/// and incoming ballistic damage (crimson edges).
pub fn draw_combat_vignettes(
    draw: &mut dyn DrawContext,
    suppression_alpha: f32,
    damage_alpha: f32,
) {
    let [sw, sh] = draw.size();
    if sw < 100.0 || sh < 100.0 {
        return;
    }
    let draw_edge_layers = |draw: &mut dyn DrawContext, alpha: f32, rgb: u32| {
        if alpha <= 0.01 {
            return;
        }
        let bands = 6usize;
        let max_thick = (sw.min(sh) * 0.11).max(16.0);
        for i in 0..bands {
            let t = 1.0 - (i as f32 / bands as f32);
            let a = ((alpha * t * t * 145.0).clamp(0.0, 200.0) as u32) << 24;
            let col = a | (rgb & 0x00FF_FFFF);
            let step = max_thick / bands as f32;
            let d = i as f32 * step;
            // Top & bottom non-overlapping edge bands
            draw.fill([d, d, (sw - d * 2.0).max(0.0), step], col);
            draw.fill([d, sh - d - step, (sw - d * 2.0).max(0.0), step], col);
            // Left & right non-overlapping side bands between top & bottom
            let side_h = (sh - (d + step) * 2.0).max(0.0);
            draw.fill([d, d + step, step, side_h], col);
            draw.fill([sw - d - step, d + step, step, side_h], col);
        }
    };
    draw_edge_layers(draw, suppression_alpha, 0x0006_080C);
    draw_edge_layers(draw, damage_alpha, 0x00CC_1414);
}

/// Ordered list of active CS:GO kill feed modifier flags to render as graphical icons.
const KILL_FEED_MOD_ORDER: [u8; 7] = [
    MOD_NOSCOPE,
    MOD_FLASHED,
    MOD_THROUGH_SMOKE,
    MOD_WALLBANG,
    MOD_HEADSHOT,
    MOD_EXPLOSIVE,
    MOD_BLAZE,
];

/// Draw a crisp 9×9 CS:GO-style graphical kill feed modifier icon at `(x, y)` with alpha `a_fg`.
fn draw_kill_modifier_icon(draw: &mut dyn DrawContext, flag: u8, x: f32, y: f32, a_fg: u32) {
    let col = |rgb: u32| a_fg | (rgb & 0x00FF_FFFF);
    match flag {
        MOD_HEADSHOT => {
            // CS:GO Headshot: white silhouette head + bold crimson crosshair locked onto temple!
            let white = col(0x00E8_EEF5);
            let red = col(0x00FF_3B30);
            draw.fill([x + 3.0, y + 2.0, 3.0, 4.0], white);
            draw.fill([x + 2.0, y + 3.0, 5.0, 2.0], white);
            draw.fill([x + 3.0, y + 6.0, 3.0, 2.0], white);
            // Red crosshair ticks + ring edges
            draw.fill([x + 4.0, y + 0.0, 1.0, 3.0], red);
            draw.fill([x + 4.0, y + 6.0, 1.0, 3.0], red);
            draw.fill([x + 0.0, y + 4.0, 3.0, 1.0], red);
            draw.fill([x + 6.0, y + 4.0, 3.0, 1.0], red);
            draw.fill([x + 2.0, y + 1.0, 5.0, 1.0], red);
            draw.fill([x + 2.0, y + 7.0, 5.0, 1.0], red);
            draw.fill([x + 1.0, y + 2.0, 1.0, 5.0], red);
            draw.fill([x + 7.0, y + 2.0, 1.0, 5.0], red);
        }
        MOD_WALLBANG => {
            // CS:GO Wallbang: bullet piercing straight through a solid brick wall!
            let wall = col(0x00A4_ACB8);
            let brick = col(0x006C_7380);
            let bullet = col(0x00FF_C857);
            let spark = col(0x00FF_F4D0);
            // Vertical brick wall in center
            draw.fill([x + 3.0, y + 0.0, 3.0, 9.0], wall);
            draw.fill([x + 3.0, y + 2.0, 3.0, 1.0], brick);
            draw.fill([x + 3.0, y + 6.0, 3.0, 1.0], brick);
            // Piercing bullet streak entering left and exiting right
            draw.fill([x + 0.0, y + 4.0, 4.0, 1.0], bullet);
            draw.fill([x + 5.0, y + 4.0, 4.0, 1.0], bullet);
            draw.fill([x + 7.0, y + 3.0, 2.0, 3.0], bullet);
            draw.fill([x + 5.0, y + 3.0, 1.0, 3.0], spark);
        }
        MOD_THROUGH_SMOKE => {
            // CS:GO Through Smoke: billowing gray/white smoke cloud with a bullet line cutting through!
            let dark_smoke = col(0x008A_94A0);
            let light_smoke = col(0x00D8_E0E8);
            let streak = col(0x00FF_D060);
            draw.fill([x + 1.0, y + 4.0, 7.0, 4.0], dark_smoke);
            draw.fill([x + 2.0, y + 2.0, 5.0, 4.0], light_smoke);
            draw.fill([x + 0.0, y + 5.0, 3.0, 3.0], light_smoke);
            draw.fill([x + 6.0, y + 4.0, 3.0, 3.0], light_smoke);
            draw.fill([x + 3.0, y + 1.0, 3.0, 2.0], light_smoke);
            // Subtle piercing shot line across the cloud
            draw.fill([x + 0.0, y + 4.0, 9.0, 1.0], streak);
        }
        MOD_FLASHED => {
            // CS:GO While Flashed: bright blinding starburst flash icon!
            let bright = col(0x00FF_FFFF);
            let core = col(0x00B8_EEFF);
            draw.fill([x + 4.0, y + 0.0, 1.0, 9.0], bright);
            draw.fill([x + 0.0, y + 4.0, 9.0, 1.0], bright);
            // Diagonal rays
            draw.fill([x + 1.0, y + 1.0, 2.0, 2.0], bright);
            draw.fill([x + 6.0, y + 1.0, 2.0, 2.0], bright);
            draw.fill([x + 1.0, y + 6.0, 2.0, 2.0], bright);
            draw.fill([x + 6.0, y + 6.0, 2.0, 2.0], bright);
            draw.fill([x + 3.0, y + 3.0, 3.0, 3.0], core);
            draw.fill([x + 4.0, y + 4.0, 1.0, 1.0], bright);
        }
        MOD_NOSCOPE => {
            // CS:GO No-Scope: scope reticle ring with a bold red diagonal slash!
            let gold = col(0x00FF_C857);
            let slash = col(0x00FF_4B40);
            draw.fill([x + 2.0, y + 1.0, 5.0, 1.0], gold);
            draw.fill([x + 2.0, y + 7.0, 5.0, 1.0], gold);
            draw.fill([x + 1.0, y + 2.0, 1.0, 5.0], gold);
            draw.fill([x + 7.0, y + 2.0, 1.0, 5.0], gold);
            draw.fill([x + 4.0, y + 0.0, 1.0, 2.0], gold);
            draw.fill([x + 4.0, y + 7.0, 1.0, 2.0], gold);
            draw.fill([x + 0.0, y + 4.0, 2.0, 1.0], gold);
            draw.fill([x + 7.0, y + 4.0, 2.0, 1.0], gold);
            // Bold red diagonal strike-through
            for k in 0..8 {
                let f = k as f32;
                draw.fill([x + f, y + f, 1.5, 1.5], slash);
            }
        }
        MOD_EXPLOSIVE => {
            // CS:GO Explosive: jagged blast starburst!
            let outer = col(0x00FF_5A1F);
            let mid = col(0x00FF_A826);
            let core = col(0x00FF_F4B8);
            draw.fill([x + 4.0, y + 0.0, 1.0, 9.0], outer);
            draw.fill([x + 0.0, y + 4.0, 9.0, 1.0], outer);
            draw.fill([x + 1.0, y + 1.0, 2.0, 2.0], outer);
            draw.fill([x + 6.0, y + 1.0, 2.0, 2.0], outer);
            draw.fill([x + 1.0, y + 6.0, 2.0, 2.0], outer);
            draw.fill([x + 6.0, y + 6.0, 2.0, 2.0], outer);
            draw.fill([x + 2.0, y + 2.0, 5.0, 5.0], mid);
            draw.fill([x + 3.0, y + 3.0, 3.0, 3.0], core);
        }
        MOD_BLAZE => {
            // CS:GO Fire / Blaze: layered flickering flame tongue!
            let red = col(0x00FF_3818);
            let orange = col(0x00FF_8C1A);
            let yellow = col(0x00FF_E258);
            draw.fill([x + 4.0, y + 0.0, 1.0, 2.0], red);
            draw.fill([x + 3.0, y + 2.0, 3.0, 2.0], red);
            draw.fill([x + 2.0, y + 4.0, 5.0, 4.0], red);
            draw.fill([x + 3.0, y + 8.0, 3.0, 1.0], red);
            draw.fill([x + 4.0, y + 2.0, 1.0, 2.0], orange);
            draw.fill([x + 3.0, y + 4.0, 3.0, 4.0], orange);
            draw.fill([x + 4.0, y + 5.0, 1.0, 3.0], yellow);
        }
        _ => {}
    }
}

/// Render the CS:GO-style Kill Feed banners in the top-right corner of the screen,
/// complete with crisp graphical modifier icons (Headshot, Wallbang, Through Smoke, Flashed, No-Scope, Blast, Blaze).
pub fn draw_kill_feed(
    draw: &mut dyn DrawContext,
    entries: &[KillFeedEntry],
    duration_secs: f32,
) {
    if entries.is_empty() {
        return;
    }
    let [sw, sh] = draw.size();
    if sw < 160.0 || sh < 120.0 {
        return;
    }
    let dur = duration_secs.max(1.0);
    let mut y = 10.0_f32;
    const ICON_W: f32 = 9.0;
    const ICON_GAP: f32 = 2.5;
    for entry in entries {
        let age = entry.received_at.elapsed().as_secs_f32();
        let rem = (dur - age).max(0.0);
        if rem <= 0.01 {
            continue;
        }
        let fade = (rem / 0.85).clamp(0.0, 1.0);
        let a_bg = ((fade * 175.0) as u32) << 24;
        let a_fg = ((fade * 255.0) as u32) << 24;

        let active_icons: Vec<u8> = KILL_FEED_MOD_ORDER
            .iter()
            .copied()
            .filter(|&f| (entry.modifiers & f) != 0)
            .collect();
        let wep_str = format!(" [{}] ", entry.weapon);
        let kw = draw.text_width(&entry.killer);
        let ww = draw.text_width(&wep_str);
        let icons_w = if active_icons.is_empty() {
            0.0
        } else {
            (active_icons.len() as f32) * (ICON_W + ICON_GAP) + 2.0
        };
        let vw = draw.text_width(&entry.victim);
        let pad_x = 6.0_f32;
        let box_w = kw + ww + icons_w + vw + pad_x * 2.0;
        let box_h = 14.0_f32;
        let x0 = sw - box_w - 10.0;

        // Sleek dark translucent pill with accent left border
        draw.fill([x0, y, box_w, box_h], a_bg | 0x000D_1117);
        let accent_rgb = if (entry.modifiers & MOD_HEADSHOT) != 0 {
            0x00FF_4B40
        } else {
            0x00E8_A838
        };
        draw.fill([x0, y, 2.0, box_h], a_fg | accent_rgb);

        let mut cx = x0 + pad_x;
        let ty = y + 3.0;
        let killer_col = a_fg | if entry.killer_is_player { 0x0058_D8FF } else { 0x00D0_D8E0 };
        let wep_col = a_fg | 0x00FF_C857;
        let victim_col = a_fg | if entry.victim_is_player { 0x00FF_8880 } else { 0x00F0_F4F8 };

        draw.text(&entry.killer, [cx, ty], killer_col, true);
        cx += kw;
        draw.text(&wep_str, [cx, ty], wep_col, true);
        cx += ww;
        for flag in active_icons {
            draw_kill_modifier_icon(draw, flag, cx, y + 2.5, a_fg);
            cx += ICON_W + ICON_GAP;
        }
        if icons_w > 0.0 {
            cx += 2.0;
        }
        draw.text(&entry.victim, [cx, ty], victim_col, true);
        y += box_h + 3.0;
    }
}

pub fn draw_tactical_hud(
    draw: &mut dyn DrawContext,
    gun: &GunDef,
    tactical: &TacticalWeaponState,
    settings: &crate::pack::weapon::ModSettings,
    ads_alpha: f32,
    recoil_pitch: f32,
    hitmarker_timer: f32,
    hitmarker_headshot: bool,
) {
    let [sw, sh] = draw.size();
    if sw < 100.0 || sh < 100.0 {
        return;
    }

    // 0. Crisp optical scope mil-dot reticle & Minecraft voxel-block circular aperture (ZERO overlapping strips!).
    let scoped = tactical.att_stats.scoped_override;
    let scope_hide_ads = settings.scope_hide_ads;
    if scoped && ads_alpha > scope_hide_ads {
        let alpha = ((ads_alpha - scope_hide_ads) / (1.0 - scope_hide_ads).max(0.05)).clamp(0.0, 1.0);
        let a_byte = ((alpha * 244.0) as u32) << 24;
        let line_col = a_byte | 0x000A_0D10;
        let cx = (sw * 0.5).floor();
        let cy = (sh * 0.5).floor();
        let target_r = (sh * 0.42).min(sw * 0.42);
        // Quantize to an exact square grid ("building a circle out of Minecraft blocks") so every step
        // is a clean square cell and NO two rectangles ever overlap to create darker seam lines.
        let r_blocks = 16i32;
        let cell = (target_r / r_blocks as f32).floor().max(4.0);
        let radius = cell * r_blocks as f32;
        let top_y = (cy - radius).max(0.0);
        let bot_y = (cy + radius).min(sh);

        if top_y > 0.0 {
            draw.fill([0.0, 0.0, sw, top_y], a_byte);
        }
        if bot_y < sh {
            draw.fill([0.0, bot_y, sw, sh - bot_y], a_byte);
        }

        let r_f = r_blocks as f32;
        for row in -r_blocks..r_blocks {
            let y0 = cy + (row as f32) * cell;
            let dy = (row as f32) + 0.5;
            let half_cols = ((r_f * r_f - dy * dy).max(0.0).sqrt()).round() as i32;
            let half_w = (half_cols as f32) * cell;
            let left_w = (cx - half_w).max(0.0);
            let right_x = (cx + half_w).min(sw);
            if left_w > 0.0 {
                draw.fill([0.0, y0, left_w, cell], a_byte);
            }
            if right_x < sw {
                draw.fill([right_x, y0, sw - right_x, cell], a_byte);
            }
        }

        draw.fill([cx - radius, cy - 0.5, radius * 2.0, 1.0], line_col);
        draw.fill([cx - 0.5, cy - radius, 1.0, radius * 2.0], line_col);
        let dot_col = (((alpha * 240.0) as u32) << 24) | 0x00FF_3B30;
        draw.fill([cx - 1.0, cy - 1.0, 2.0, 2.0], dot_col);
        for step in 1..=4 {
            let d = step as f32 * (radius * 0.18);
            draw.fill([cx - 2.5, cy + d - 0.5, 5.0, 1.0], line_col);
            draw.fill([cx - 2.5, cy - d - 0.5, 5.0, 1.0], line_col);
            draw.fill([cx + d - 0.5, cy - 2.5, 1.0, 5.0], line_col);
            draw.fill([cx - d - 0.5, cy - 2.5, 1.0, 5.0], line_col);
        }
    }

    // Note: non-sniper Tactical Red Dot reticle is rendered diegetically in 3D on the gun model
    // inside `hand_drawn.rs` so it naturally moves with walk-bob, recoil, and weapon sway!

    // 1. Subtle dynamic hipfire crosshair (fades out completely while aiming down sights).
    let hip_vis = (1.0 - ads_alpha * 1.8).clamp(0.0, 1.0);
    if hip_vis > 0.05 && tactical.action == PendingAction::None {
        let cx = sw * 0.5;
        let cy = sh * 0.5;
        let gap = 5.0 + gun.fire.hipfire_spread * 1.5 + recoil_pitch.abs() * 2.4;
        let len = 4.5;
        let alpha = ((hip_vis * 190.0) as u32) << 24;
        let col = alpha | 0x00F2_F5F8;
        draw.fill([cx - 0.5, cy - gap - len, 1.0, len], col);
        draw.fill([cx - 0.5, cy + gap, 1.0, len], col);
        draw.fill([cx - gap - len, cy - 0.5, len, 1.0], col);
        draw.fill([cx + gap, cy - 0.5, len, 1.0], col);
    }

    // 1b. Crisp diagonal X Hitmarker (white for body, bright red-gold double-X for headshot!)
    if hitmarker_timer > 0.0 {
        let cx = sw * 0.5;
        let cy = sh * 0.5;
        let alpha = ((hitmarker_timer / 0.14).clamp(0.0, 1.0) * 245.0) as u32;
        let col = (alpha << 24) | if hitmarker_headshot { 0x00FF_3828 } else { 0x00F8_FAFC };
        let steps = if hitmarker_headshot { 6 } else { 4 };
        for i in 0..steps {
            let d = 3.0 + i as f32 * 1.3;
            let sz = if hitmarker_headshot { 1.8 } else { 1.4 };
            draw.fill([cx - d - sz * 0.5, cy - d - sz * 0.5, sz, sz], col);
            draw.fill([cx + d - sz * 0.5, cy - d - sz * 0.5, sz, sz], col);
            draw.fill([cx - d - sz * 0.5, cy + d - sz * 0.5, sz, sz], col);
            draw.fill([cx + d - sz * 0.5, cy + d - sz * 0.5, sz, sz], col);
        }
    }

    // 2. Always-visible floating chambered-round + magazine / shell-tube icons (NO gray background box!).
    let jammed = tactical.jam.is_jammed();
    let color_by_type = settings.mag_hud_color_by_ammo_type;
    let mag_w = 8.0;
    let mag_h = 18.0;
    let mag_gap = 4.0;
    let chamber_w = 10.0;
    let right_x = sw - 16.0;
    let base_y = sh - mag_h - 14.0;
    let is_shell_fed = tactical.feed_mode == FeedMode::Shell;

    let (start_x, row_w) = if is_shell_fed {
        // Tube-fed shotguns / revolvers / RPG-7: show chamber shell + ONE clean tube bar + big loose shell count!
        let count_str = if tactical.creative_mode {
            "x∞".to_string()
        } else {
            format!("x{}", tactical.inventory_ammo)
        };
        let count_w = draw.text_width(&count_str).max(20.0);
        let tube_w = 12.0;
        let rw = chamber_w + 4.0 + tube_w + 8.0 + count_w;
        let sx = right_x - rw;
        let mut x = sx;

        draw_chamber_round_icon(
            draw,
            x,
            base_y - 1.0,
            tactical.chambered,
            gun.category == "shotgun",
            tactical.chamber_btype,
            color_by_type,
            jammed,
        );
        x += chamber_w + 4.0;

        if let Some(ins) = tactical.inserted_mag {
            draw_mag_icon(
                draw,
                x,
                base_y - 2.0,
                tube_w,
                mag_h + 2.0,
                ins.rounds,
                ins.capacity,
                &tactical.inserted_rounds,
                true,
                color_by_type,
                jammed,
            );
        }
        x += tube_w + 8.0;
        let count_col = if jammed {
            JAM_DARK_RED
        } else if color_by_type {
            bullet_hud_color(tactical.loose_ammo_btype, false)
        } else if !tactical.creative_mode && tactical.inventory_ammo == 0 {
            ACCENT_RED
        } else {
            TEXT_MAIN
        };
        draw.text(&count_str, [x, base_y + 4.0], count_col, true);
        (sx, rw)
    } else {
        let total_mags = tactical.spare_mags.len() + 1;
        let rw = chamber_w + 4.0 + (total_mags as f32) * (mag_w + mag_gap) + 4.0;
        let sx = right_x - rw;
        let mut x = sx;

        // Upright bullet & casing icon showing whether a round is currently chambered (+1).
        draw_chamber_round_icon(
            draw,
            x,
            base_y - 1.0,
            tactical.chambered,
            gun.category == "shotgun",
            tactical.chamber_btype,
            color_by_type,
            jammed,
        );
        x += chamber_w + 4.0;

        // Inserted magazine (slightly taller with baseplate highlight), or hollow empty-magwell outline when NO MAG!
        if let Some(ins) = tactical.inserted_mag {
            draw_mag_icon(
                draw,
                x,
                base_y - 2.0,
                mag_w + 1.0,
                mag_h + 2.0,
                ins.rounds,
                ins.capacity,
                &tactical.inserted_rounds,
                true,
                color_by_type,
                jammed,
            );
        } else {
            let w = mag_w + 1.0;
            let h = mag_h + 2.0;
            let y = base_y - 2.0;
            let dim = 0x887A_828E;
            draw.fill([x, y, w, 1.0], dim);
            draw.fill([x, y + h - 1.0, w, 1.0], dim);
            draw.fill([x, y, 1.0, h], dim);
            draw.fill([x + w - 1.0, y, 1.0, h], dim);
        }
        x += mag_w + mag_gap + 4.0;
        // Each spare magazine with its own persistent remaining ammo bar (colored by ammo type when enabled!)
        for (idx, mag) in tactical.spare_mags.iter().enumerate() {
            let rounds_slice = tactical
                .spare_mag_rounds
                .get(idx)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            draw_mag_icon(
                draw,
                x,
                base_y,
                mag_w,
                mag_h,
                mag.rounds,
                mag.capacity,
                rounds_slice,
                false,
                color_by_type,
                jammed,
            );
            x += mag_w + mag_gap;
        }
        (sx, rw)
    };

    // Big bold orange JAMMED banner centered right over the dark-red ammo icons!
    if jammed {
        let label = "JAMMED";
        let cx = start_x + row_w * 0.5;
        draw_big_orange_banner(draw, label, cx, base_y + 1.0);
    }

    // Minimal fire mode label floating above the mag icons
    let (mode_str, mode_col) = match tactical.fire_mode {
        FireMode::Safe => ("SAFE", TEXT_DIM),
        FireMode::Semi => ("SEMI", TEXT_MAIN),
        FireMode::Burst => ("BURST", ACCENT_AMBER),
        FireMode::Auto => ("AUTO", ACCENT_GREEN),
    };
    let mw = draw.text_width(mode_str);
    draw.text(mode_str, [right_x - mw, base_y - 14.0], mode_col, true);

    // Optional Ready or Not mag-check text floating above when `[C]` is pressed
    if tactical.mag_check_timer > 0.0 {
        let mag_text = match tactical.inserted_mag {
            Some(m) => m.weight_label(),
            None => "NO MAG",
        };
        let chamber_str = if tactical.chambered { " +1" } else { "" };
        let line = format!("{mag_text}{chamber_str}");
        let lw = draw.text_width(&line);
        let col = if jammed {
            JAM_ORANGE
        } else if mag_text == "EMPTY" || mag_text == "NEARLY EMPTY" {
            ACCENT_RED
        } else if mag_text == "FULL" {
            ACCENT_GREEN
        } else {
            ACCENT_AMBER
        };
        draw.text(&line, [right_x - lw, base_y - 26.0], col, true);
    }
}

/// Distinct high-contrast HUD bar color for each `BulletType` (no low-ammo red darkening!).
/// `alt` provides the secondary stripe color for two-tone rounds like Dragon's Breath (purple + white).
fn bullet_hud_color(bt: BulletType, alt: bool) -> u32 {
    match bt {
        BulletType::Fmj => 0xEE58_D66D,
        BulletType::Tracer => 0xEEFF_6A24,
        BulletType::Ap => 0xEE4A_B8FF,
        BulletType::Hp => 0xEEFF_C83A,
        BulletType::Subsonic => 0xEE66_DEC8,
        BulletType::Blaze => 0xEEFF_3818,
        BulletType::DragonsBreath => {
            if alt {
                0xEEF6_EEFF
            } else {
                0xEEB8_4DFF
            }
        }
        BulletType::Buckshot => 0xEED8_362C,
        BulletType::Slug => 0xEE46_DE7E,
        other => (other.color_argb() & 0x00FF_FFFF) | 0xEE00_0000,
    }
}

/// Draw an upright bullet + brass casing icon strictly for the `+1` chambered round.
#[allow(clippy::too_many_arguments)]
fn draw_chamber_round_icon(
    draw: &mut dyn DrawContext,
    x: f32,
    y: f32,
    chambered: bool,
    is_shotgun: bool,
    chamber_btype: Option<BulletType>,
    color_by_type: bool,
    jammed: bool,
) {
    if !chambered {
        return;
    }

    // Crisp 1px dark silhouette outline
    draw.fill([x + 1.0, y + 1.0, 7.0, 18.0], MAG_OUTLINE);

    if is_shotgun {
        let bt = chamber_btype.unwrap_or(BulletType::Buckshot);
        let hull = if jammed {
            JAM_DARK_RED
        } else if color_by_type {
            bullet_hud_color(bt, false)
        } else {
            0xFFD6_2822
        };
        let brass = if jammed { JAM_DARK_RED_DIM } else { 0xFFE8_BC48 };
        draw.fill([x + 2.0, y + 2.0, 5.0, 10.0], hull);
        if !jammed && color_by_type && bt == BulletType::DragonsBreath {
            // Crisp white band across purple Dragon's Breath hull
            draw.fill([x + 2.0, y + 5.0, 5.0, 3.0], 0xFFF6_EEFF);
        }
        draw.fill([x + 2.0, y + 12.0, 5.0, 5.0], brass);
        draw.fill([x + 1.5, y + 16.5, 6.0, 1.5], brass);
    } else {
        let bt = chamber_btype.unwrap_or(BulletType::Fmj);
        let tip = if jammed {
            JAM_DARK_RED
        } else if color_by_type && bt != BulletType::Fmj {
            bullet_hud_color(bt, false)
        } else {
            0xFFDC_7E3A
        };
        let case = if jammed { JAM_DARK_RED_DIM } else { 0xFFE8_BC48 };
        let rim = if jammed { JAM_DARK_RED_DIM } else { 0xFFC6_982E };
        // Bullet tip (tapered)
        draw.fill([x + 3.5, y + 2.0, 2.0, 2.0], tip);
        draw.fill([x + 2.5, y + 4.0, 4.0, 3.0], tip);
        if !jammed && color_by_type && bt == BulletType::DragonsBreath {
            draw.fill([x + 2.5, y + 5.0, 4.0, 1.5], 0xFFF6_EEFF);
        }
        // Brass neck + casing body
        draw.fill([x + 2.5, y + 7.0, 4.0, 1.5], case);
        draw.fill([x + 2.0, y + 8.5, 5.0, 8.0], case);
        // Base extractor rim
        draw.fill([x + 1.5, y + 16.5, 6.0, 1.5], rim);
    }
}

/// Draw a bold 2× pixel-art orange banner (`JAMMED`) centered at `(cx, y)` so it stands out big over the ammo icons.
fn draw_big_orange_banner(draw: &mut dyn DrawContext, text: &str, cx: f32, y: f32) {
    // 5×7 bitmap glyphs for J, A, M, E, D rendered at 2× pixel scale (10×14 px per letter!).
    let glyph = |ch: char| -> [u8; 7] {
        match ch {
            'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
            'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
            'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
            'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
            'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
            _ => [0; 7],
        }
    };
    let px = 2.0_f32;
    let adv = 6.0 * px;
    let total_w = (text.len() as f32) * adv - px;
    let [sw, _] = draw.size();
    let max_x = (sw - total_w - 8.0).max(8.0);
    let mut gx = (cx - total_w * 0.5).clamp(8.0, max_x);
    let gy = y;

    for ch in text.chars() {
        let rows = glyph(ch);
        for (r, &bits) in rows.iter().enumerate() {
            for c in 0..5 {
                if (bits & (1 << (4 - c))) != 0 {
                    let rx = gx + c as f32 * px;
                    let ry = gy + r as f32 * px;
                    draw.fill([rx + 1.0, ry + 1.0, px, px], 0xDD18_0804);
                    draw.fill([rx, ry, px, px], JAM_ORANGE);
                }
            }
        }
        gx += adv;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mag_icon(
    draw: &mut dyn DrawContext,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rounds: u16,
    capacity: u16,
    round_types: &[BulletType],
    is_inserted: bool,
    color_by_type: bool,
    jammed: bool,
) {
    draw.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], MAG_OUTLINE);
    draw.fill([x, y, w, h], if jammed { 0x8824_0808 } else { MAG_EMPTY_BG });

    let plate_col = if jammed {
        JAM_DARK_RED
    } else if is_inserted {
        TEXT_MAIN
    } else {
        TEXT_DIM
    };
    draw.fill([x - 1.0, y + h, w + 2.0, 2.0], plate_col);

    if capacity == 0 || rounds == 0 {
        return;
    }

    if jammed {
        let ratio = (rounds as f32 / capacity as f32).clamp(0.0, 1.0);
        let fill_h = (h * ratio).max(2.0);
        draw.fill([x + 1.0, y + h - fill_h, w - 2.0, fill_h], JAM_DARK_RED);
        return;
    }

    if color_by_type && !round_types.is_empty() {
        // Layered bottom-to-top per-bullet ammo-type bars (NO low-ammo red darkening!).
        let cap_f = capacity.max(rounds) as f32;
        let n = (rounds as usize).min(round_types.len());
        let mut i = 0usize;
        while i < n {
            let bt = round_types[i];
            let start = i;
            while i < n && round_types[i] == bt {
                i += 1;
            }
            let y_bot = y + h - (start as f32 / cap_f) * h;
            let y_top = y + h - (i as f32 / cap_f) * h;
            let seg_h = (y_bot - y_top).max(1.5);
            let draw_y = (y_bot - seg_h).max(y);
            if bt == BulletType::DragonsBreath && seg_h >= 3.0 {
                // Two-tone purple & white alternating bands for Dragon's Breath!
                let stripe = 2.0_f32;
                let mut sy = draw_y;
                let mut alt = false;
                while sy < y_bot {
                    let sh = stripe.min(y_bot - sy);
                    draw.fill([x + 1.0, sy, w - 2.0, sh], bullet_hud_color(bt, alt));
                    sy += sh;
                    alt = !alt;
                }
            } else {
                draw.fill([x + 1.0, draw_y, w - 2.0, seg_h], bullet_hud_color(bt, false));
            }
        }
    } else {
        let ratio = (rounds as f32 / capacity as f32).clamp(0.0, 1.0);
        let fill_h = (h * ratio).max(2.0);
        let fill_col = if color_by_type {
            // Color-by-type enabled without detailed slice: use clean default color with zero low-ammo darkening.
            ACCENT_GREEN
        } else if ratio > 0.5 {
            ACCENT_GREEN
        } else if ratio > 0.2 {
            ACCENT_AMBER
        } else {
            ACCENT_RED
        };
        draw.fill([x + 1.0, y + h - fill_h, w - 2.0, fill_h], fill_col);
    }
}

/// Group a weapon's `allowed_attachments` into ordered `(slot_name, Vec<att_id>)` buckets.
pub fn gun_attachment_slots(reg: &GunpackRegistry, gun: &GunDef) -> Vec<(String, Vec<String>)> {
    let mut slots: Vec<(String, Vec<String>)> = Vec::new();
    for att_id in gun.allowed_attachments.iter() {
        let Some(def) = reg.attachments.get(att_id) else {
            continue;
        };
        if let Some((_, list)) = slots.iter_mut().find(|(s, _)| s == &def.slot) {
            list.push(att_id.clone());
        } else {
            slots.push((def.slot.clone(), vec![att_id.clone()]));
        }
    }
    slots
}

pub fn draw_attachment_menu(
    draw: &mut dyn DrawContext,
    sw: f32,
    sh: f32,
    reg: &GunpackRegistry,
    gun: &GunDef,
    equipped: &[String],
    cursor: usize,
) {
    let slots = gun_attachment_slots(reg, gun);
    let card_w = 160.0;
    let card_h = 24.0;
    let gap = 5.0;
    let bx = (sw * 0.5 - card_w - 64.0).max(16.0);
    let total_h = (slots.len().max(1) as f32) * (card_h + gap);
    let by = sh * 0.5 - total_h * 0.5;

    draw.text("CUSTOMIZE WEAPON", [bx, by - 14.0], ACCENT_AMBER, true);
    if slots.is_empty() {
        draw.fill([bx - 1.0, by - 1.0, card_w + 2.0, card_h + 2.0], 0x8838_424E);
        draw.fill([bx, by, card_w, card_h], 0x9910_141B);
        draw.text("No compatible attachments", [bx + 8.0, by + 8.0], TEXT_DIM, true);
        return;
    }

    let safe_cursor = cursor % slots.len();
    let mut active_def = None;

    for (i, (slot_name, options)) in slots.iter().enumerate() {
        let y = by + i as f32 * (card_h + gap);
        let selected = safe_cursor == i;
        let current_id = options
            .iter()
            .find(|id| equipped.iter().any(|e| e == *id));
        let current_def = current_id.and_then(|id| reg.attachments.get(id));
        if selected {
            active_def = current_def;
        }
        let val_name = current_def
            .map(|d| d.display_name.as_str())
            .unwrap_or("Standard");
        let is_equipped = current_def.is_some();

        let bg = if selected { 0xCC1E_2834 } else { 0x9910_141B };
        let border = if selected {
            ACCENT_AMBER
        } else if is_equipped {
            ACCENT_GREEN
        } else {
            0x8838_424E
        };
        draw.fill([bx - 1.0, y - 1.0, card_w + 2.0, card_h + 2.0], border);
        draw.fill([bx, y, card_w, card_h], bg);
        let slot_upper = slot_name.to_ascii_uppercase();
        draw.text(&slot_upper, [bx + 6.0, y + 3.0], TEXT_DIM, false);
        let vcol = if is_equipped { ACCENT_GREEN } else { TEXT_MAIN };
        draw.text(val_name, [bx + 6.0, y + 13.0], vcol, true);
    }

    let mut stats_y = by + total_h + 4.0;
    if let Some(def) = active_def {
        if !def.pros.is_empty() {
            draw.text(&def.pros, [bx, stats_y], ACCENT_GREEN, true);
            stats_y += 10.0;
        }
        if !def.cons.is_empty() {
            draw.text(&def.cons, [bx, stats_y], ACCENT_RED, true);
        }
    } else {
        draw.text("Factory Standard", [bx, stats_y], TEXT_DIM, true);
    }
}
