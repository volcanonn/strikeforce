//! Real Horizon items (`strikeforce:gun`, `strikeforce:ammo`, `strikeforce:magazine`),
//! creative tab population, hover tooltips, shared caliber ammo consumption, and live
//! rounds-fired tracking.

use std::collections::{BTreeMap, BTreeSet};

use mod_api::{Host, ItemStack, PlayerRef, ServerHost, Tag, Text};

use crate::gameplay::ammo::{
    BulletType, decode_rounds_rle, encode_rounds_rle, format_mag_composition,
};
use crate::pack::GunpackRegistry;
use crate::pack::weapon::{FeedMode, GunDef};

/// Return the weapon's configured `display_name` verbatim (already normalized on import in `weapons.json`).
pub fn format_gun_name(gun: &GunDef) -> String {
    let raw = gun.display_name.trim();
    if raw.is_empty() {
        gun.key.clone()
    } else {
        raw.to_string()
    }
}

/// Format an ammo caliber key like `"tac:762x39"` or `"tacz:556x45"` into `"7.62x39"` / `"5.56x45"`.
pub fn format_ammo_name(ammo_key: &str) -> String {
    let short = ammo_key.split_once(':').map(|(_, s)| s).unwrap_or(ammo_key);
    match short.to_ascii_lowercase().as_str() {
        "762x39" => "7.62x39mm".to_string(),
        "762x51" | "308" => "7.62x51mm (.308)".to_string(),
        "762x54" => "7.62x54mmR".to_string(),
        "762x25" => "7.62x25mm".to_string(),
        "556x45" | "nato_556_bullet" => "5.56x45mm".to_string(),
        "545x39" => "5.45x39mm".to_string(),
        "9mm" | "bullet_9mm" => "9x19mm".to_string(),
        "45acp" | "bullet_45" => ".45 ACP".to_string(),
        "50ae" | "ae50" => ".50 AE".to_string(),
        "50bmg" | "bmg50" => ".50 BMG".to_string(),
        "338" | "lapua338" => ".338 Lapua".to_string(),
        "12g" | "10_gauge" | "bullet_12g" | "shell" => "12 Gauge".to_string(),
        "57x28" => "5.7x28mm".to_string(),
        "46x30" => "4.6x30mm".to_string(),
        "357" | "magnum357" => ".357 Magnum".to_string(),
        other => other.replace('_', " ").to_ascii_uppercase(),
    }
}

/// Populate a category-specific Minecraft: Strike Force Creative tab.
pub fn populate_creative_tab(
    host: &dyn Host,
    reg: &GunpackRegistry,
    tab_id: &str,
    out: &mut Vec<ItemStack>,
) {
    let target_cat = match tab_id {
        "strikeforce:rifles" => Some("rifle"),
        "strikeforce:smgs" => Some("smg"),
        "strikeforce:pistols" => Some("pistol"),
        "strikeforce:shotguns" => Some("shotgun"),
        "strikeforce:snipers" => Some("sniper"),
        "strikeforce:mgs" => Some("mg"),
        "strikeforce:ammo" => {
            // 1. Loose ammo stacks (64 for bullets, 16 for 12g shotgun shells)
            let mut calibers: BTreeSet<&str> = BTreeSet::new();
            // 2. Physical magazines (1 per unique `(ammo_key, mag_style)` family, pre-loaded)
            let mut mags: BTreeMap<(&str, &str), u16> = BTreeMap::new();
            for gun in reg.guns.iter() {
                if !gun.ammo_key.is_empty() {
                    calibers.insert(gun.ammo_key.as_str());
                    if gun.feed_mode == FeedMode::Mag && !gun.mag_style.is_empty() {
                        let entry = mags
                            .entry((gun.ammo_key.as_str(), gun.mag_style.as_str()))
                            .or_insert(gun.reload.mag_capacity);
                        if gun.reload.mag_capacity > *entry {
                            *entry = gun.reload.mag_capacity;
                        }
                    }
                }
            }
            for ammo_key in calibers {
                let stack_sz = ammo_max_stack(ammo_key, &reg.settings);
                let def_bt = BulletType::default_for_caliber(ammo_key);
                if let Some(stack) =
                    make_ammo_stack_typed(host, ammo_key, def_bt, stack_sz, &reg.settings)
                {
                    out.push(stack);
                }
                if is_shotgun_ammo(ammo_key) {
                    for &bt in &BulletType::SPECIAL_SHOTGUN_VARIANTS {
                        if let Some(stack) =
                            make_ammo_stack_typed(host, ammo_key, bt, stack_sz, &reg.settings)
                        {
                            out.push(stack);
                        }
                    }
                } else if !is_rpg_ammo(ammo_key) {
                    // Add special tactical & Minecraft-native variants for primary calibers so the tab stays clean!
                    let low = ammo_key.to_ascii_lowercase();
                    if low.contains("556")
                        || low.contains("762x39")
                        || low.contains("9mm")
                        || low.contains("308")
                        || low.contains("762x51")
                        || low.contains("50bmg")
                    {
                        for &bt in &BulletType::SPECIAL_BULLET_VARIANTS {
                            if let Some(stack) =
                                make_ammo_stack_typed(host, ammo_key, bt, stack_sz, &reg.settings)
                            {
                                out.push(stack);
                            }
                        }
                    }
                }
            }
            for ((ammo_key, mag_style), cap) in mags {
                let def_bt = BulletType::default_for_caliber(ammo_key);
                if let Some(stack) = make_mag_stack(
                    host,
                    &MagItemState {
                        ammo_key: ammo_key.to_string(),
                        mag_style: mag_style.to_string(),
                        rounds: cap,
                        cap,
                        rle: encode_rounds_rle(&vec![def_bt; cap as usize]),
                    },
                ) {
                    out.push(stack);
                }
            }
            return;
        }
        _ => return,
    };

    if let Some(cat) = target_cat {
        for gun in reg.guns.iter() {
            if gun.category.eq_ignore_ascii_case(cat)
                && let Some(stack) = make_gun_stack(host, gun, 0)
            {
                out.push(stack);
            }
        }
    }
}

/// Persisted tactical state stored inside a `strikeforce:gun` item's `minecraft:custom_data`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GunItemState {
    pub fired: u32,
    /// `None` = brand-new item (`FeedMode::Mag` starts with no magazine inserted; `FeedMode::Shell` has its built-in tube).
    pub has_mag: Option<bool>,
    pub mag_rounds: Option<u16>,
    /// Compact RLE per-bullet LIFO round sequence stored in the inserted magazine / tube (`"25:0,5:1"`).
    pub mag_rle: Option<String>,
    pub chambered: Option<bool>,
    /// Exact `BulletType` currently chambered (`+1`).
    pub chamber_btype: Option<BulletType>,
    pub jam: u8,
    /// Mounted attachment IDs from `config/strikeforce/attachments.json`.
    pub attachments: Vec<String>,
}

/// Construct a real `strikeforce:gun` `ItemStack` with non-italic `minecraft:item_name`
/// and `minecraft:custom_data` storing `sf_gun`, `fired`, and optional saved ammo/attachment state.
pub fn make_gun_stack(host: &dyn Host, gun: &GunDef, fired: u32) -> Option<ItemStack> {
    make_gun_stack_with_state(
        host,
        gun,
        GunItemState {
            fired,
            ..Default::default()
        },
    )
}

pub fn make_gun_stack_with_state(
    host: &dyn Host,
    gun: &GunDef,
    state: GunItemState,
) -> Option<ItemStack> {
    let safe_name = format_gun_name(gun)
        .replace(['"', '\\', '\n', '\r'], "");
    let safe_key = gun.key.replace(['"', '\\', '\n', '\r'], "");
    let mut custom = format!("sf_gun:\"{safe_key}\",fired:{}", state.fired);
    if let Some(hm) = state.has_mag {
        custom.push_str(&format!(",has_mag:{}", if hm { 1 } else { 0 }));
    }
    if let Some(m) = state.mag_rounds {
        custom.push_str(&format!(",mag:{m}"));
    }
    if let Some(rle) = state.mag_rle.as_deref()
        && !rle.is_empty()
    {
        let safe_rle = rle.replace(['"', '\\', '\n', '\r'], "");
        custom.push_str(&format!(",mag_rle:\"{safe_rle}\""));
    }
    if let Some(ch) = state.chambered {
        custom.push_str(&format!(",chamber:{}", if ch { 1 } else { 0 }));
    }
    if let Some(bt) = state.chamber_btype {
        custom.push_str(&format!(",ch_bt:{}", bt.as_u8()));
    }
    if state.jam != 0 {
        custom.push_str(&format!(",jam:{}", state.jam));
    }
    if !state.attachments.is_empty() {
        let joined = state
            .attachments
            .iter()
            .map(|s| s.replace('"', "").replace('\\', "").replace(',', ""))
            .collect::<Vec<_>>()
            .join(",");
        custom.push_str(&format!(",atts:\"{joined}\""));
    }
    let snbt = format!(
        "{{id:\"strikeforce:gun\",count:1,components:{{\"minecraft:item_name\":\"{safe_name}\",\"minecraft:custom_data\":{{{custom}}}}}}}"
    );
    host.item_from_snbt(&snbt)
}

/// True when an ammo caliber is a 12-gauge / shotgun shell (stacks via `strikeforce:shotgun_shell`).
pub fn is_shotgun_ammo(ammo_key: &str) -> bool {
    let low = ammo_key.to_ascii_lowercase();
    low.contains("12g") || low.contains("gauge") || low.contains("shell")
}

/// True when an ammo caliber is an RPG / rocket warhead (stacks via `strikeforce:rpg_rocket`, default 1).
pub fn is_rpg_ammo(ammo_key: &str) -> bool {
    let low = ammo_key.to_ascii_lowercase();
    low.contains("rpg") || low.contains("missile") || low.contains("rocket")
}

/// Configured max stack size for an ammo caliber from `settings.json`.
pub fn ammo_max_stack(ammo_key: &str, settings: &crate::pack::weapon::ModSettings) -> u32 {
    if is_rpg_ammo(ammo_key) {
        settings.rpg_rocket_stack_size.max(1) as u32
    } else if is_shotgun_ammo(ammo_key) {
        settings.shotgun_shell_stack_size.max(1) as u32
    } else {
        settings.ammo_stack_size.max(1) as u32
    }
}

/// Construct a real loose ammo `ItemStack` of the default round type for `ammo_key`.
pub fn make_ammo_stack(
    host: &dyn Host,
    ammo_key: &str,
    count: u32,
    settings: &crate::pack::weapon::ModSettings,
) -> Option<ItemStack> {
    make_ammo_stack_typed(
        host,
        ammo_key,
        BulletType::default_for_caliber(ammo_key),
        count,
        settings,
    )
}

/// Construct a real loose ammo `ItemStack` with a specific `BulletType` (Tracer, AP, HP, Subsonic,
/// Blaze, Dragon's Breath, Slug, Tipped Potion, etc.) and configured `minecraft:max_stack_size`.
pub fn make_ammo_stack_typed(
    host: &dyn Host,
    ammo_key: &str,
    btype: BulletType,
    count: u32,
    settings: &crate::pack::weapon::ModSettings,
) -> Option<ItemStack> {
    let is_rpg = is_rpg_ammo(ammo_key);
    let is_shell = !is_rpg && is_shotgun_ammo(ammo_key);
    let item_id = if is_rpg {
        "strikeforce:rpg_rocket"
    } else if is_shell {
        "strikeforce:shotgun_shell"
    } else {
        "strikeforce:ammo"
    };
    let max_stack = ammo_max_stack(ammo_key, settings);
    let def_bt = BulletType::default_for_caliber(ammo_key);
    let label = if is_rpg {
        format!("{} Rocket", format_ammo_name(ammo_key))
    } else if btype != def_bt {
        format!("{} {} {}", format_ammo_name(ammo_key), btype.short_label(), if is_shell { "Shells" } else { "Ammo" })
    } else if is_shell {
        format!("{} Shells", format_ammo_name(ammo_key))
    } else {
        format!("{} Ammo", format_ammo_name(ammo_key))
    }
    .replace('"', "")
    .replace('\\', "");
    let safe_ammo = ammo_key.replace(['"', '\\', '\n', '\r'], "");
    let bt_u8 = btype.as_u8();
    let snbt = format!(
        "{{id:\"{item_id}\",count:{},components:{{\"minecraft:item_name\":\"{label}\",\"minecraft:max_stack_size\":{max_stack},\"minecraft:custom_data\":{{sf_ammo:\"{safe_ammo}\",sf_btype:{bt_u8}}}}}}}",
        count.clamp(1, max_stack)
    );
    host.item_from_snbt(&snbt)
}

/// Read the `BulletType` of a loose ammo stack (falls back cleanly to `default_for_caliber`).
pub fn ammo_type_from_stack(stack: &ItemStack, ammo_key: &str) -> BulletType {
    let mut found = None;
    for_each_custom_data(stack, |key, cv| {
        if key == "sf_btype"
            && let Some(n) = nbt_as_i64(cv)
        {
            found = Some(BulletType::from_u8(n.clamp(0, 255) as u8));
        }
    });
    found.unwrap_or_else(|| BulletType::default_for_caliber(ammo_key))
}

/// Enforce `settings.json` max stack limits (`ammo_stack_size`, `shotgun_shell_stack_size`,
/// `rpg_rocket_stack_size`, `throwable_stack_size`) and `stack_overflow_policy` (`"truncate"`,
/// `"keep"`, or `"split_or_drop"`) across a player's inventory.
pub fn enforce_inventory_stack_limits(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    settings: &crate::pack::weapon::ModSettings,
    grenade_keys: &[mod_api::ItemKey; 5],
) {
    let policy = settings.stack_overflow_policy.as_str();
    let Some(slots) = player.inventory_slots(host) else {
        return;
    };
    for (slot_idx, mut stack) in slots {
        let limit: Option<u32> = if let Some(ammo_key) = ammo_key_from_stack(&stack) {
            Some(ammo_max_stack(&ammo_key, settings))
        } else if grenade_keys.contains(&stack.item()) {
            Some(settings.throwable_stack_size.max(1) as u32)
        } else {
            None
        };
        let Some(max_sz) = limit else {
            continue;
        };
        let cur = stack.count();
        if cur <= max_sz || policy.eq_ignore_ascii_case("keep") {
            continue;
        }
        if policy.eq_ignore_ascii_case("split_or_drop") {
            let mut extra = cur - max_sz;
            if let Some(ammo_key) = ammo_key_from_stack(&stack) {
                let bt = ammo_type_from_stack(&stack, &ammo_key);
                if let Some(clamped) = make_ammo_stack_typed(host, &ammo_key, bt, max_sz, settings) {
                    let _ = player.update_inventory_slot(host, slot_idx, clamped);
                }
                while extra > 0 {
                    let take = extra.min(max_sz);
                    if let Some(piece) = make_ammo_stack_typed(host, &ammo_key, bt, take, settings) {
                        let _ = player.give_stack(host, piece);
                    }
                    extra -= take;
                }
            } else {
                let _ = stack.set_count(max_sz);
                let _ = player.update_inventory_slot(host, slot_idx, stack);
            }
        } else {
            // Default `"truncate"`: trim oversized stacks cleanly down to the server's configured cap.
            if let Some(ammo_key) = ammo_key_from_stack(&stack) {
                let bt = ammo_type_from_stack(&stack, &ammo_key);
                if let Some(clamped) = make_ammo_stack_typed(host, &ammo_key, bt, max_sz, settings) {
                    let _ = player.update_inventory_slot(host, slot_idx, clamped);
                }
            } else {
                let _ = stack.set_count(max_sz);
                let _ = player.update_inventory_slot(host, slot_idx, stack);
            }
        }
    }
}

/// Persisted state stored inside a physical `strikeforce:magazine` item (max stack 1, real durability bar!).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MagItemState {
    pub ammo_key: String,
    pub mag_style: String,
    pub rounds: u16,
    pub cap: u16,
    /// Compact RLE per-bullet LIFO sequence (`"25:0,5:1"`).
    pub rle: String,
}

impl MagItemState {
    /// Decode the per-bullet LIFO round stack, seamlessly upgrading legacy magazines without `mag_rle`.
    pub fn rounds_vec(&self) -> Vec<BulletType> {
        let mut v = decode_rounds_rle(&self.rle, self.cap);
        let def_bt = BulletType::default_for_caliber(&self.ammo_key);
        let target = (self.rounds as usize).min(self.cap as usize);
        while v.len() < target {
            v.push(def_bt);
        }
        v.truncate(target);
        v
    }
}

fn format_mag_style_label(style: &str) -> &'static str {
    match style {
        "rifle_ak" => "AK Mag",
        "rifle_stanag" => "Rifle Mag",
        "smg_stick" => "SMG Mag",
        "pistol" => "Pistol Mag",
        "drum" => "Drum Mag",
        "box" => "Ammo Box",
        "sniper" => "Sniper Mag",
        _ => "Magazine",
    }
}

/// Construct a real `strikeforce:magazine` `ItemStack` (max stack 1) with Minecraft's native
/// durability bar (`minecraft:max_damage` + `minecraft:damage`) reflecting remaining rounds!
pub fn make_mag_stack(host: &dyn Host, st: &MagItemState) -> Option<ItemStack> {
    let cap = st.cap.max(1);
    let rounds = st.rounds.min(cap);
    let damage = cap.saturating_sub(rounds);
    let label = format!(
        "{} {}",
        format_ammo_name(&st.ammo_key),
        format_mag_style_label(&st.mag_style)
    )
    .replace('"', "")
    .replace('\\', "");
    let safe_ammo = st.ammo_key.replace('"', "").replace('\\', "");
    let safe_style = st.mag_style.replace('"', "").replace('\\', "");
    let rle_str = if !st.rle.is_empty() || rounds == 0 {
        st.rle.replace(['"', '\\', '\n', '\r'], "")
    } else {
        encode_rounds_rle(&vec![
            BulletType::default_for_caliber(&st.ammo_key);
            rounds as usize
        ])
    };
    let snbt = format!(
        "{{id:\"strikeforce:magazine\",count:1,components:{{\"minecraft:item_name\":\"{label}\",\"minecraft:max_damage\":{cap},\"minecraft:damage\":{damage},\"minecraft:custom_data\":{{mag_ammo:\"{safe_ammo}\",mag_style:\"{safe_style}\",mag_rounds:{rounds},mag_cap:{cap},mag_rle:\"{rle_str}\"}}}}}}"
    );
    host.item_from_snbt(&snbt)
}

/// Read `MagItemState` from a `strikeforce:magazine` `ItemStack`'s `minecraft:custom_data`.
pub fn mag_state_from_stack(stack: &ItemStack) -> Option<MagItemState> {
    let mut ammo_key = None;
    let mut mag_style = String::from("rifle_stanag");
    let mut rounds = None;
    let mut cap = None;
    let mut rle = String::new();
    for_each_custom_data(stack, |key, cv| match (key, cv) {
        ("mag_ammo", Tag::String(s)) => ammo_key = Some(s.to_string_lossy()),
        ("mag_style", Tag::String(s)) => mag_style = s.to_string_lossy(),
        ("mag_rle", Tag::String(s)) => rle = s.to_string_lossy(),
        ("mag_rounds", cv) => {
            if let Some(n) = nbt_as_i64(cv) {
                rounds = Some(n.clamp(0, u16::MAX as i64) as u16);
            }
        }
        ("mag_cap", cv) => {
            if let Some(n) = nbt_as_i64(cv) {
                cap = Some(n.clamp(1, u16::MAX as i64) as u16);
            }
        }
        _ => {}
    });
    let ammo_key = ammo_key?;
    let cap = cap.unwrap_or(30).max(1);
    let rounds = rounds.unwrap_or(cap).min(cap);
    Some(MagItemState {
        ammo_key,
        mag_style,
        rounds,
        cap,
        rle,
    })
}

/// Read `sf_gun` from a held `ItemStack`'s `minecraft:custom_data`.
pub fn gun_key_from_stack(stack: &ItemStack) -> Option<String> {
    read_custom_string(stack, "sf_gun")
}

/// Read `sf_ammo` from an `ItemStack`'s `minecraft:custom_data`.
pub fn ammo_key_from_stack(stack: &ItemStack) -> Option<String> {
    read_custom_string(stack, "sf_ammo")
}

/// Read persisted `GunItemState` (`fired`, `mag`, `chamber`, `jam`) from a gun `ItemStack`.
pub fn gun_state_from_stack(stack: &ItemStack) -> GunItemState {
    let mut state = GunItemState::default();
    for_each_custom_data(stack, |key, cv| {
        if key == "atts"
            && let Tag::String(s) = cv
        {
            state.attachments = s
                .to_string_lossy()
                .split(',')
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .collect();
            return;
        }
        if key == "mag_rle"
            && let Tag::String(s) = cv
        {
            state.mag_rle = Some(s.to_string_lossy());
            return;
        }
        if let Some(n) = nbt_as_i64(cv) {
            match key {
                "fired" => state.fired = n.max(0) as u32,
                "has_mag" => state.has_mag = Some(n != 0),
                "mag" => state.mag_rounds = Some(n.max(0) as u16),
                "chamber" => state.chambered = Some(n != 0),
                "ch_bt" => state.chamber_btype = Some(BulletType::from_u8(n.clamp(0, 255) as u8)),
                "jam" => state.jam = n.clamp(0, 3) as u8,
                _ => {}
            }
        }
    });
    state
}

/// Count total matching loose ammo rounds (`strikeforce:ammo` / `strikeforce:shotgun_shell`).
pub fn count_inventory_ammo(stacks: &[ItemStack], ammo_key: &str) -> u32 {
    let mut total = 0u32;
    for stack in stacks {
        if ammo_key_from_stack(stack).as_deref() == Some(ammo_key) {
            total = total.saturating_add(stack.count() as u32);
        }
    }
    total
}

/// Load or swap a physical magazine from inventory into the gun:
/// - If the gun previously had NO magazine (`!had_old_mag`), the loaded magazine is **consumed** from
///   its inventory slot (it is now physically inside the gun — no phantom mag left behind!).
/// - If the gun ALREADY had a magazine (`had_old_mag`), that old magazine (even if `0/30` empty!)
///   is returned to that inventory slot with its exact remaining rounds and durability bar!
pub fn swap_inventory_magazine(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    gun: &GunDef,
    had_old_mag: bool,
    old_mag_rounds: u16,
    old_mag_rle: &str,
    gun_mag_cap: u16,
    drop_old_mag: bool,
) -> Option<(u16, String)> {
    let slots = player.inventory_slots(host)?;
    let mut best: Option<(u32, MagItemState)> = None;
    for (slot_idx, stack) in slots {
        if let Some(m) = mag_state_from_stack(&stack)
            && m.ammo_key == gun.ammo_key
            && (gun.mag_style.is_empty() || m.mag_style == gun.mag_style)
            && m.rounds > 0
            && best.as_ref().is_none_or(|(_, b)| m.rounds > b.rounds)
        {
            best = Some((slot_idx, m));
        }
    }
    let (best_slot, chosen) = best?;
    let chosen_rle = encode_rounds_rle(&chosen.rounds_vec());
    if had_old_mag {
        // Preserve the ejected magazine's true capacity and exact per-bullet RLE composition!
        let old_cap = gun_mag_cap.max(gun.reload.mag_capacity).max(1);
        let ejected = MagItemState {
            ammo_key: gun.ammo_key.clone(),
            mag_style: if gun.mag_style.is_empty() {
                chosen.mag_style.clone()
            } else {
                gun.mag_style.clone()
            },
            rounds: old_mag_rounds.min(old_cap),
            cap: old_cap,
            rle: old_mag_rle.to_string(),
        };
        if drop_old_mag {
            let _ = player.set_inventory_slot(host, best_slot, None);
            if let Some(ejected_stack) = make_mag_stack(host, &ejected) {
                let _ = player.drop_stack(host, ejected_stack, false);
            }
        } else if let Some(ejected_stack) = make_mag_stack(host, &ejected) {
            let _ = player.update_inventory_slot(host, best_slot, ejected_stack);
        }
    } else {
        let _ = player.set_inventory_slot(host, best_slot, None);
    }
    Some((chosen.rounds, chosen_rle))
}

/// Eject/unload the gun's currently inserted magazine directly into the player's inventory
/// with its exact remaining rounds, per-bullet RLE composition, and durability bar.
pub fn eject_gun_magazine(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    gun: &GunDef,
    old_mag_rounds: u16,
    old_mag_rle: &str,
    gun_mag_cap: u16,
) {
    let cap = gun_mag_cap.max(gun.reload.mag_capacity).max(1);
    let ejected = MagItemState {
        ammo_key: gun.ammo_key.clone(),
        mag_style: if gun.mag_style.is_empty() {
            "rifle_stanag".to_string()
        } else {
            gun.mag_style.clone()
        },
        rounds: old_mag_rounds.min(cap),
        cap,
        rle: old_mag_rle.to_string(),
    };
    if let Some(ejected_stack) = make_mag_stack(host, &ejected) {
        let _ = player.give_stack(host, ejected_stack);
    }
}

/// Update an existing `strikeforce:magazine` `ItemStack` in-place (durability bar + `mag_rounds` + `mag_rle`)
/// without needing a `Host` reference (used by Bundle-style `Hooks::item_stacked_on_other`!).
pub fn apply_mag_state_in_place(stack: &mut ItemStack, mag: &MagItemState) -> bool {
    let cap = mag.cap.max(1);
    let rounds = mag.rounds.min(cap);
    let damage = cap.saturating_sub(rounds) as u32;
    let mut patch = stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default();
    patch.remove(&"minecraft:damage".into());
    patch.remove(&"!minecraft:damage".into());
    let custom_key = "minecraft:custom_data".into();
    let mut custom = match patch.get(&custom_key) {
        Some(Tag::Compound(c)) => c.clone(),
        _ => mod_api::Compound::new(),
    };
    custom.insert("mag_ammo".into(), Tag::String(mag.ammo_key.as_str().into()));
    custom.insert("mag_style".into(), Tag::String(mag.mag_style.as_str().into()));
    custom.insert("mag_rounds".into(), Tag::Int(rounds as i32));
    custom.insert("mag_cap".into(), Tag::Int(cap as i32));
    custom.insert("mag_rle".into(), Tag::String(mag.rle.as_str().into()));
    patch.insert(custom_key, Tag::Compound(custom));
    stack.set_damage(damage);
    stack.set_components(patch).is_ok()
}

/// Bundle-style inventory loading: pack up to `take_limit` matching loose ammo rounds from
/// `ammo_stack` onto the top of `mag_stack`'s LIFO round sequence.
/// Returns `Some((updated_mag, taken_count))` if at least 1 round was packed.
pub fn bundle_pack_into_mag(
    mag_stack: &ItemStack,
    ammo_stack: &ItemStack,
    single_round: bool,
) -> Option<(ItemStack, u32)> {
    let mut mag = mag_state_from_stack(mag_stack)?;
    if mag.rounds >= mag.cap {
        return None;
    }
    let ammo_key = ammo_key_from_stack(ammo_stack)?;
    if ammo_key != mag.ammo_key {
        return None;
    }
    let bt = ammo_type_from_stack(ammo_stack, &ammo_key);
    let space = (mag.cap - mag.rounds) as u32;
    let avail = ammo_stack.count();
    let take = if single_round {
        1.min(space).min(avail)
    } else {
        space.min(avail)
    };
    if take == 0 {
        return None;
    }
    let mut rounds_vec = mag.rounds_vec();
    for _ in 0..take {
        if rounds_vec.len() < mag.cap as usize {
            rounds_vec.push(bt);
        }
    }
    mag.rounds = rounds_vec.len() as u16;
    mag.rle = encode_rounds_rle(&rounds_vec);
    let mut updated_mag = mag_stack.clone();
    if apply_mag_state_in_place(&mut updated_mag, &mag) {
        Some((updated_mag, take))
    } else {
        None
    }
}

/// Right-clicking a held `strikeforce:magazine` packs matching loose ammo from inventory onto the top
/// of the magazine LIFO stack (preserving exact per-bullet types such as Tracer/AP/Blaze/Dragon's Breath!).
pub fn repack_held_magazine(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    stack: &ItemStack,
) -> bool {
    let Some(mut mag) = mag_state_from_stack(stack) else {
        return false;
    };
    if mag.rounds >= mag.cap {
        return false;
    }
    let Some(slot) = player.selected_slot(host) else {
        return false;
    };
    let is_creative = player.is_creative(host).unwrap_or(false);
    let space = mag.cap - mag.rounds;
    let loaded = consume_inventory_ammo_typed(host, player, &mag.ammo_key, space, is_creative);
    if loaded.is_empty() {
        return false;
    }
    let mut stack_vec = mag.rounds_vec();
    for bt in loaded {
        if stack_vec.len() < mag.cap as usize {
            stack_vec.push(bt);
        }
    }
    mag.rounds = stack_vec.len() as u16;
    mag.rle = encode_rounds_rle(&stack_vec);
    if let Some(updated) = make_mag_stack(host, &mag) {
        let _ = player.update_inventory_slot(host, slot as u32, updated);
        true
    } else {
        false
    }
}

#[inline]
fn nbt_as_i64(tag: &Tag) -> Option<i64> {
    match tag {
        Tag::Byte(n) => Some(*n as i64),
        Tag::Short(n) => Some(*n as i64),
        Tag::Int(n) => Some(*n as i64),
        Tag::Long(n) => Some(*n),
        _ => None,
    }
}

fn for_each_custom_data(stack: &ItemStack, mut f: impl FnMut(&str, &Tag)) {
    let Some(comps) = stack.components().map(|c| c.as_nbt()) else {
        return;
    };
    for (k, v) in comps {
        if k.to_string_lossy() == "minecraft:custom_data"
            && let Tag::Compound(custom) = v
        {
            for (ck, cv) in custom {
                f(ck.to_string_lossy().as_ref(), cv);
            }
        }
    }
}

fn read_custom_string(stack: &ItemStack, field: &str) -> Option<String> {
    let mut found = None;
    for_each_custom_data(stack, |key, cv| {
        if found.is_none()
            && key == field
            && let Tag::String(s) = cv
        {
            found = Some(s.to_string_lossy());
        }
    });
    found
}

/// Update the player's gun item in `target_slot` (or currently selected hotbar slot when `None`)
/// in-place with persisted magazine, per-bullet RLE, chambered bullet type, jam, attachments, and fired count.
#[allow(clippy::too_many_arguments)]
pub fn update_gun_state_in_slot_typed(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    gun: &GunDef,
    target_slot: Option<usize>,
    increment_fired: bool,
    has_mag: bool,
    mag_rounds: u16,
    mag_rle: Option<String>,
    chambered: bool,
    chamber_btype: Option<BulletType>,
    jam: u8,
    attachments: Option<Vec<String>>,
) {
    let Some(slots) = player.inventory_slots(host) else {
        return;
    };
    let chosen_slot = target_slot
        .filter(|&s| {
            slots
                .iter()
                .any(|(idx, st)| *idx as usize == s && gun_key_from_stack(st).as_deref() == Some(gun.key.as_str()))
        })
        .or_else(|| player.selected_slot(host));
    let Some(slot) = chosen_slot else {
        return;
    };
    let Some((_, stack)) = slots.into_iter().find(|(idx, _)| *idx as usize == slot) else {
        return;
    };
    if gun_key_from_stack(&stack).as_deref() != Some(gun.key.as_str()) {
        return;
    }
    let prev = gun_state_from_stack(&stack);
    let next = GunItemState {
        fired: if increment_fired {
            prev.fired.saturating_add(1)
        } else {
            prev.fired
        },
        has_mag: Some(has_mag),
        mag_rounds: Some(mag_rounds),
        mag_rle: mag_rle.or(prev.mag_rle),
        chambered: Some(chambered),
        chamber_btype: if chambered {
            chamber_btype.or(prev.chamber_btype)
        } else {
            None
        },
        jam,
        attachments: attachments.unwrap_or(prev.attachments),
    };
    if let Some(updated) = make_gun_stack_with_state(host, gun, next) {
        if let Err(err) = player.update_inventory_slot(host, slot as u32, updated) {
            eprintln!("[Strike Force] update_inventory_slot({slot}) failed: {err:?}");
        }
    } else {
        eprintln!("[Strike Force] make_gun_stack_with_state failed for {}", gun.key);
    }
}

/// Update the player's currently held gun item in-place with persisted magazine, per-bullet RLE,
/// chambered bullet type, jam, and fired count.
#[allow(clippy::too_many_arguments)]
pub fn update_held_gun_state_typed(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    gun: &GunDef,
    increment_fired: bool,
    has_mag: bool,
    mag_rounds: u16,
    mag_rle: Option<String>,
    chambered: bool,
    chamber_btype: Option<BulletType>,
    jam: u8,
    attachments: Option<Vec<String>>,
) {
    update_gun_state_in_slot_typed(
        host,
        player,
        gun,
        None,
        increment_fired,
        has_mag,
        mag_rounds,
        mag_rle,
        chambered,
        chamber_btype,
        jam,
        attachments,
    );
}

/// Convenience wrapper preserving existing per-bullet RLE & chamber type on the held gun item.
#[allow(clippy::too_many_arguments)]
pub fn update_held_gun_state(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    gun: &GunDef,
    increment_fired: bool,
    has_mag: bool,
    mag_rounds: u16,
    chambered: bool,
    jam: u8,
    attachments: Option<Vec<String>>,
) {
    update_held_gun_state_typed(
        host,
        player,
        gun,
        increment_fired,
        has_mag,
        mag_rounds,
        None,
        chambered,
        None,
        jam,
        attachments,
    );
}

/// Consume up to `needed` matching loose ammo rounds from inventory and return their exact `BulletType`s!
/// In Creative mode, peeks the first matching loose ammo type (or default caliber type) without depleting stacks.
pub fn consume_inventory_ammo_typed(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    ammo_key: &str,
    needed: u16,
    is_creative: bool,
) -> Vec<BulletType> {
    let Some(slots) = player.inventory_slots(host) else {
        return if is_creative {
            vec![BulletType::default_for_caliber(ammo_key); needed as usize]
        } else {
            Vec::new()
        };
    };
    if is_creative {
        // In Creative, prefer any special ammo type the player put in their inventory for easy testing!
        let preferred = slots
            .iter()
            .find(|(_, s)| ammo_key_from_stack(s).as_deref() == Some(ammo_key))
            .map(|(_, s)| ammo_type_from_stack(s, ammo_key))
            .unwrap_or_else(|| BulletType::default_for_caliber(ammo_key));
        return vec![preferred; needed as usize];
    }
    let mut remaining = needed;
    let mut out = Vec::with_capacity(needed as usize);

    for (slot_idx, mut stack) in slots {
        if remaining == 0 {
            break;
        }
        if ammo_key_from_stack(&stack).as_deref() != Some(ammo_key) {
            continue;
        }
        let bt = ammo_type_from_stack(&stack, ammo_key);
        let have = stack.count() as u16;
        let take = have.min(remaining);
        let left = have - take;
        if left == 0 {
            let _ = player.set_inventory_slot(host, slot_idx, None);
        } else {
            let _ = stack.set_count(left as u32);
            let _ = player.update_inventory_slot(host, slot_idx, stack);
        }
        for _ in 0..take {
            out.push(bt);
        }
        remaining -= take;
    }
    out
}

/// Append rich tactical metadata to hover tooltips for `strikeforce:gun`, `strikeforce:magazine`, and `strikeforce:ammo`.
pub fn append_item_tooltip(
    reg: &GunpackRegistry,
    stack: &ItemStack,
    use_key: &Text,
    lines: &mut Vec<(Text, u32)>,
) {
    // 1. Gun tooltip: Caliber, RPM / DMG / Mag size, and live Rounds Fired counter
    if let Some(gun_key) = gun_key_from_stack(stack)
        && let Some(id) = reg.find_gun_id(&gun_key)
        && let Some(gun) = reg.gun(id)
    {
        let ammo_label = format_ammo_name(&gun.ammo_key);
        let st = gun_state_from_stack(stack);
        let att_stats = crate::pack::weapon::AttachmentStats::compute(
            st.attachments
                .iter()
                .filter_map(|id| reg.attachments.get(id)),
        );
        let eff_cap = att_stats
            .effective_mag_capacity(gun.reload.mag_capacity)
            .max(1);
        let has_mag = st.has_mag.unwrap_or(gun.feed_mode == FeedMode::Shell);
        let cur_ch = if st.chambered.unwrap_or(false) { "+1" } else { "" };
        let status = if has_mag {
            let cur_mag = st.mag_rounds.unwrap_or(0);
            format!("{cur_mag}{cur_ch}/{eff_cap}")
        } else {
            format!("No Mag{cur_ch}")
        };
        lines.push((
            Text::literal(format!("Ammo: {ammo_label}  ({status})")),
            0xFFFF_C857,
        ));
        if let Some(bt) = st.chamber_btype {
            lines.push((
                Text::literal(format!("Chambered: {}", bt.short_label())),
                bt.color_argb(),
            ));
        } else if let Some(rle) = st.mag_rle.as_deref()
            && !rle.is_empty()
        {
            let loaded = decode_rounds_rle(rle, eff_cap);
            if !loaded.is_empty() {
                lines.push((
                    Text::literal(format!("Loaded: {}", format_mag_composition(&loaded))),
                    loaded.last().copied().unwrap_or(BulletType::Fmj).color_argb(),
                ));
            }
        }
        lines.push((
            Text::literal(format!(
                "{:.0} RPM  |  {:.1} DMG",
                gun.fire.rpm, gun.ballistics.damage
            )),
            0xFFB8_C2CC,
        ));
        lines.push((
            Text::literal(format!("Rounds Fired: {}", st.fired)),
            0xFF8C_96A3,
        ));
        return;
    }

    // 2. Physical Magazine tooltip: remaining rounds, per-bullet composition, caliber, and repack hint
    if let Some(mag) = mag_state_from_stack(stack) {
        let ammo_label = format_ammo_name(&mag.ammo_key);
        let col = if mag.rounds == 0 {
            0xFFFF_5555
        } else if mag.rounds < mag.cap {
            0xFFFF_C857
        } else {
            0xFF66_E07A
        };
        lines.push((
            Text::literal(format!("Rounds: {} / {}  ({ammo_label})", mag.rounds, mag.cap)),
            col,
        ));
        if reg.settings.mag_tooltip_show_contents {
            let rounds_v = mag.rounds_vec();
            if !rounds_v.is_empty() {
                lines.push((
                    Text::literal(format!("Load: {}", format_mag_composition(&rounds_v))),
                    rounds_v.last().copied().unwrap_or(BulletType::Fmj).color_argb(),
                ));
            }
        }
        if mag.rounds < mag.cap {
            lines.push((
                use_key.clone().append(Text::literal(" or click ammo onto mag to load")),
                0xFFB8_C2CC,
            ));
        }
        return;
    }

    // 3. Shared Ammo tooltip: round type badge + compatible guns that take this caliber
    if let Some(ammo_key) = ammo_key_from_stack(stack) {
        let bt = ammo_type_from_stack(stack, &ammo_key);
        lines.push((
            Text::literal(format!("Round Type: {}", bt.short_label())),
            bt.color_argb(),
        ));
        let compat: Vec<String> = reg
            .guns
            .iter()
            .filter(|g| g.ammo_key == ammo_key)
            .take(5)
            .map(format_gun_name)
            .collect();
        let total = reg.guns.iter().filter(|g| g.ammo_key == ammo_key).count();
        if !compat.is_empty() {
            let extra = total.saturating_sub(compat.len());
            let suffix = if extra > 0 {
                format!(" +{extra} more")
            } else {
                String::new()
            };
            lines.push((
                Text::literal(format!("Fits: {}{}", compat.join(", "), suffix)),
                0xFFB8_C2CC,
            ));
        }
    }
}
