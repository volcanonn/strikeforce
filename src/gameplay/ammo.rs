//! Per-bullet ammunition types & compact Run-Length Encoded (RLE) magazine stack storage.
//!
//! Every individual round inside a magazine, shotgun tube, or chamber carries a 1-byte
//! `BulletType` stored in LIFO order (last round loaded into a magazine is the first round
//! chambered & fired, matching real firearms). RLE compresses a homogeneous 30-round magazine
//! to just 4 ASCII bytes (`"30:0"`) while supporting arbitrarily mixed custom loads (`"25:0,5:1"`).

/// Per-bullet round classification (1 byte per round in RLE storage).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BulletType {
    /// Standard Full Metal Jacket (balanced damage, velocity, penetration).
    #[default]
    Fmj = 0,
    /// Glowing tracer round — visible flight streak for tracking drop & suppressing fire.
    Tracer = 1,
    /// Armor-Piercing — higher armor ignore & wall penetration, slightly lower flesh damage.
    Ap = 2,
    /// Hollow Point — higher unarmored flesh damage, weak against armor & walls.
    Hp = 3,
    /// Subsonic — slower velocity, heavier drop, quieter report, zero supersonic crack.
    Subsonic = 4,
    /// Incendiary ("Blaze" / real-world Dragon's Breath) — sparks in flight, ignites targets & blocks.
    Blaze = 5,
    /// Minecraft Dragon's Breath — spawns a short-lived purple ender-acid lingering cloud on impact.
    DragonsBreath = 6,
    /// Standard 12-gauge buckshot pellet spread.
    Buckshot = 7,
    /// Heavy single 12-gauge rifled slug — high accuracy, velocity, and wall penetration.
    Slug = 8,
    /// Minecraft Tipped Potion rounds (16..=23).
    TippedPoison = 16,
    TippedSlowness = 17,
    TippedWeakness = 18,
    TippedWither = 19,
    TippedSpectral = 20,
    TippedLevitation = 21,
    TippedHarming = 22,
    TippedHealing = 23,
}

/// Ballistic stat modifiers applied per-bullet when firing a given `BulletType`.
#[derive(Clone, Copy, Debug)]
pub struct BulletModifiers {
    pub damage_scale: f32,
    pub speed_scale: f64,
    pub gravity_scale: f64,
    pub spread_scale: f32,
    pub armor_ignore_add: f32,
    pub pen_power_add: f32,
    pub volume_scale: f32,
    pub force_single_pellet: bool,
    pub is_tracer: bool,
    pub is_subsonic: bool,
    pub is_blaze: bool,
    pub is_dragons_breath: bool,
}

impl BulletType {
    /// All standard rifle/pistol/SMG/sniper/MG variants shown in the Creative Ammo tab.
    pub const SPECIAL_BULLET_VARIANTS: [BulletType; 9] = [
        BulletType::Tracer,
        BulletType::Ap,
        BulletType::Hp,
        BulletType::Subsonic,
        BulletType::Blaze,
        BulletType::DragonsBreath,
        BulletType::TippedPoison,
        BulletType::TippedWither,
        BulletType::TippedSpectral,
    ];

    /// All shotgun variants shown in the Creative Ammo tab (in addition to default Buckshot).
    pub const SPECIAL_SHOTGUN_VARIANTS: [BulletType; 4] = [
        BulletType::Slug,
        BulletType::Blaze,
        BulletType::DragonsBreath,
        BulletType::Tracer,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Fmj,
            1 => Self::Tracer,
            2 => Self::Ap,
            3 => Self::Hp,
            4 => Self::Subsonic,
            5 => Self::Blaze,
            6 => Self::DragonsBreath,
            7 => Self::Buckshot,
            8 => Self::Slug,
            16 => Self::TippedPoison,
            17 => Self::TippedSlowness,
            18 => Self::TippedWeakness,
            19 => Self::TippedWither,
            20 => Self::TippedSpectral,
            21 => Self::TippedLevitation,
            22 => Self::TippedHarming,
            23 => Self::TippedHealing,
            _ => Self::Fmj,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// Default round type for a caliber when no `sf_btype` tag is present.
    pub fn default_for_caliber(ammo_key: &str) -> Self {
        if crate::gameplay::items::is_shotgun_ammo(ammo_key) {
            Self::Buckshot
        } else {
            Self::Fmj
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Fmj => "FMJ",
            Self::Tracer => "Tracer",
            Self::Ap => "AP",
            Self::Hp => "HP",
            Self::Subsonic => "Subsonic",
            Self::Blaze => "Blaze",
            Self::DragonsBreath => "Dragon's Breath",
            Self::Buckshot => "Buckshot",
            Self::Slug => "Slug",
            Self::TippedPoison => "Poison",
            Self::TippedSlowness => "Slowness",
            Self::TippedWeakness => "Weakness",
            Self::TippedWither => "Wither",
            Self::TippedSpectral => "Spectral",
            Self::TippedLevitation => "Levitation",
            Self::TippedHarming => "Harming",
            Self::TippedHealing => "Healing",
        }
    }

    pub fn color_argb(self) -> u32 {
        match self {
            Self::Fmj | Self::Buckshot => 0xFFD8_DEE8,
            Self::Tracer => 0xFFFF_5E42,
            Self::Ap => 0xFF68_B5FF,
            Self::Hp => 0xFFFF_C857,
            Self::Subsonic => 0xFF9A_B0C8,
            Self::Blaze => 0xFFFF_8824,
            Self::DragonsBreath => 0xFFD2_52FF,
            Self::Slug => 0xFF66_E07A,
            Self::TippedPoison => 0xFF56_C846,
            Self::TippedSlowness => 0xFF7B_A0C4,
            Self::TippedWeakness => 0xFF8C_8C98,
            Self::TippedWither => 0xFF6E_4652,
            Self::TippedSpectral => 0xFFFF_E866,
            Self::TippedLevitation => 0xFFE6_E0FF,
            Self::TippedHarming => 0xFFA8_2632,
            Self::TippedHealing => 0xFFFF_5C8A,
        }
    }

    pub fn modifiers(self) -> BulletModifiers {
        let base = BulletModifiers {
            damage_scale: 1.0,
            speed_scale: 1.0,
            gravity_scale: 1.0,
            spread_scale: 1.0,
            armor_ignore_add: 0.0,
            pen_power_add: 0.0,
            volume_scale: 1.0,
            force_single_pellet: false,
            is_tracer: false,
            is_subsonic: false,
            is_blaze: false,
            is_dragons_breath: false,
        };
        match self {
            Self::Fmj | Self::Buckshot => base,
            Self::Tracer => BulletModifiers {
                is_tracer: true,
                ..base
            },
            Self::Ap => BulletModifiers {
                damage_scale: 0.90,
                speed_scale: 1.08,
                armor_ignore_add: 0.35,
                pen_power_add: 0.70,
                ..base
            },
            Self::Hp => BulletModifiers {
                damage_scale: 1.24,
                armor_ignore_add: -0.50,
                pen_power_add: -0.40,
                ..base
            },
            Self::Subsonic => BulletModifiers {
                damage_scale: 0.94,
                speed_scale: 0.72,
                gravity_scale: 1.45,
                volume_scale: 0.65,
                is_subsonic: true,
                ..base
            },
            Self::Blaze => BulletModifiers {
                damage_scale: 0.92,
                speed_scale: 0.88,
                is_blaze: true,
                ..base
            },
            Self::DragonsBreath => BulletModifiers {
                damage_scale: 0.88,
                speed_scale: 0.86,
                is_dragons_breath: true,
                ..base
            },
            Self::Slug => BulletModifiers {
                damage_scale: 1.15,
                speed_scale: 1.45,
                gravity_scale: 0.75,
                spread_scale: 0.25,
                armor_ignore_add: 0.20,
                pen_power_add: 0.85,
                force_single_pellet: true,
                ..base
            },
            Self::TippedHealing => BulletModifiers {
                damage_scale: 0.0,
                ..base
            },
            Self::TippedPoison
            | Self::TippedSlowness
            | Self::TippedWeakness
            | Self::TippedWither
            | Self::TippedSpectral
            | Self::TippedLevitation
            | Self::TippedHarming => BulletModifiers {
                damage_scale: 0.92,
                ..base
            },
        }
    }
}

/// Encode a bottom-to-top LIFO slice of `BulletType`s using compact Run-Length Encoding (`"25:0,5:1"`).
pub fn encode_rounds_rle(rounds: &[BulletType]) -> String {
    if rounds.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(rounds.len().min(32) * 3);
    let mut cur = rounds[0];
    let mut run: usize = 1;
    for &bt in &rounds[1..] {
        if bt == cur {
            run += 1;
        } else {
            if !out.is_empty() {
                out.push(',');
            }
            use std::fmt::Write as _;
            let _ = write!(out, "{run}:{}", cur.as_u8());
            cur = bt;
            run = 1;
        }
    }
    if !out.is_empty() {
        out.push(',');
    }
    use std::fmt::Write as _;
    let _ = write!(out, "{run}:{}", cur.as_u8());
    out
}

/// Decode a compact RLE string (`"25:0,5:1"`) into a bottom-to-top LIFO `Vec<BulletType>`.
pub fn decode_rounds_rle(encoded: &str, max_cap: u16) -> Vec<BulletType> {
    let cap = max_cap as usize;
    let mut out = Vec::with_capacity(cap.min(128));
    if encoded.is_empty() || cap == 0 {
        return out;
    }
    for part in encoded.split(',') {
        let Some((cnt_s, ty_s)) = part.split_once(':') else {
            continue;
        };
        let Ok(cnt) = cnt_s.trim().parse::<usize>() else {
            continue;
        };
        let Ok(ty) = ty_s.trim().parse::<u8>() else {
            continue;
        };
        let bt = BulletType::from_u8(ty);
        let room = cap.saturating_sub(out.len());
        let take = cnt.min(room);
        for _ in 0..take {
            out.push(bt);
        }
        if out.len() >= cap {
            break;
        }
    }
    out
}

/// Format a concise human-readable composition summary (e.g. `"25 FMJ, 5 Tracer"` or `"All Blaze"`).
pub fn format_mag_composition(rounds: &[BulletType]) -> String {
    if rounds.is_empty() {
        return "Empty".to_string();
    }
    let mut counts: Vec<(BulletType, usize)> = Vec::new();
    for &bt in rounds {
        if let Some((_, c)) = counts.iter_mut().find(|(t, _)| *t == bt) {
            *c += 1;
        } else {
            counts.push((bt, 1));
        }
    }
    if counts.len() == 1 {
        return counts[0].0.short_label().to_string();
    }
    counts
        .into_iter()
        .take(4)
        .map(|(bt, c)| format!("{c} {}", bt.short_label()))
        .collect::<Vec<_>>()
        .join(", ")
}
