//! Tactical Plate Carrier (`strikeforce:bulletproof_vest`) and replaceable Ballistic Armor Plates
//! (`strikeforce:armor_plate`):
//! - Worn in the vanilla chestplate armor slot (slot 38).
//! - Plate count, HP per plate, base absorption fraction, and AP bypass scaling are all configured
//!   verbatim in `config/strikeforce/settings.json`.
//! - Right-clicking with an `strikeforce:armor_plate` inserts a fresh plate (`+plate_hp_per_plate` HP).
//! - Absorbs torso shots based on the bullet's `armor_ignore` (HP rounds are heavily stopped;
//!   AP rounds punch through; headshots bypass chest armor).

use mod_api::{Host, ItemStack, PlayerRef, ServerHost, SoundSource, Tag, Text};

use crate::pack::weapon::ModSettings;

/// Vanilla player inventory slot index for the Chestplate armor slot.
pub const CHESTPLATE_SLOT: u32 = 38;

/// Compute total maximum plate HP from `settings.json`.
#[inline]
pub fn max_plate_hp(settings: &ModSettings) -> u16 {
    let plates = (settings.plate_carrier_max_plates.max(1)) as u16;
    let per = settings.plate_hp_per_plate.max(1);
    plates.saturating_mul(per)
}

/// Construct a `strikeforce:bulletproof_vest` Plate Carrier with explicit plate HP (`0..=max_plate_hp`).
pub fn make_plate_carrier(host: &dyn Host, plate_hp: u16, settings: &ModSettings) -> Option<ItemStack> {
    let max_hp = max_plate_hp(settings);
    let per = settings.plate_hp_per_plate.max(1);
    let hp = plate_hp.min(max_hp);
    let plates = hp.div_ceil(per);
    let damage = max_hp.saturating_sub(hp);
    let snbt = format!(
        "{{id:\"strikeforce:bulletproof_vest\",count:1,components:{{\"minecraft:item_name\":\"Tactical Plate Carrier\",\"minecraft:max_damage\":{max_hp},\"minecraft:damage\":{damage},\"minecraft:custom_data\":{{sf_plate_hp:{hp},sf_plates:{plates}}}}}}}"
    );
    host.item_from_snbt(&snbt)
}

/// Read `(plate_hp, max_hp)` from a `strikeforce:bulletproof_vest` stack (defaults fresh un-tagged vests to full).
pub fn plate_hp_from_stack(
    stack: &ItemStack,
    vest_key: mod_api::ItemKey,
    settings: &ModSettings,
) -> Option<(u16, u16)> {
    if stack.item() != vest_key {
        return None;
    }
    let max_hp = max_plate_hp(settings);
    let mut hp: Option<u16> = None;
    if let Some(comps) = stack.components().map(|c| c.as_nbt()) {
        for (k, v) in comps {
            if k.to_string_lossy() == "minecraft:custom_data"
                && let Tag::Compound(custom) = v
            {
                for (ck, cv) in custom {
                    if ck.to_string_lossy() == "sf_plate_hp" {
                        let n = match cv {
                            Tag::Byte(x) => Some(*x as i64),
                            Tag::Short(x) => Some(*x as i64),
                            Tag::Int(x) => Some(*x as i64),
                            Tag::Long(x) => Some(*x),
                            _ => None,
                        };
                        if let Some(v) = n {
                            hp = Some(v.clamp(0, max_hp as i64) as u16);
                        }
                    }
                }
            }
        }
    }
    Some((hp.unwrap_or(max_hp), max_hp))
}

/// Right-click with an `strikeforce:armor_plate` to slide a fresh ballistic plate into the player's
/// equipped Plate Carrier (slot 38). Returns `true` if a plate was inserted.
pub fn insert_armor_plate(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: mod_api::Hand,
    plate_item: mod_api::ItemKey,
    vest_key: mod_api::ItemKey,
    settings: &ModSettings,
) -> bool {
    let Some(slots) = player.inventory_slots(host) else {
        return false;
    };
    let Some((_, vest_stack)) = slots
        .iter()
        .find(|(idx, s)| *idx == CHESTPLATE_SLOT && s.item() == vest_key)
    else {
        let _ = player.tell(
            host,
            Text::literal("[Strike Force] Equip a Tactical Plate Carrier in your chest slot to insert plates."),
        );
        return false;
    };
    let max_hp = max_plate_hp(settings);
    let per = settings.plate_hp_per_plate.max(1);
    let (cur_hp, _) = plate_hp_from_stack(vest_stack, vest_key, settings).unwrap_or((max_hp, max_hp));
    if cur_hp >= max_hp {
        return false;
    }
    let new_hp = cur_hp.saturating_add(per).min(max_hp);
    let Some(updated_vest) = make_plate_carrier(host, new_hp, settings) else {
        return false;
    };
    let _ = player.update_inventory_slot(host, CHESTPLATE_SLOT, updated_vest);

    // Consume 1 armor plate in survival from the active hand.
    if !player.is_creative(host).unwrap_or(false) {
        let target_slot = match hand {
            mod_api::Hand::Main => player.selected_slot(host).map(|s| s as u32),
            mod_api::Hand::Off => Some(40),
        };
        if let Some(slot) = target_slot
            && let Some((_, mut pstack)) = slots
                .into_iter()
                .find(|(i, s)| *i == slot && s.item() == plate_item)
        {
            let left = pstack.count().saturating_sub(1);
            if left == 0 {
                let _ = player.set_inventory_slot(host, slot, None);
            } else {
                let _ = pstack.set_count(left);
                let _ = player.update_inventory_slot(host, slot, pstack);
            }
        }
    }

    let ent = player.entity();
    if let (Some(level), Some(pos)) = (ent.level(host), ent.position(host)) {
        level.play_sound(
            host,
            "minecraft:item.armor.equip_iron",
            pos,
            SoundSource::Players,
            0.95,
            1.15,
        );
    }
    true
}

/// Absorb incoming ballistic torso damage using the target player's worn Plate Carrier.
/// Headshots bypass chest armor; higher `armor_ignore` (e.g. AP rounds) punches deeper through plates.
/// Returns `(remaining_flesh_damage, plate_broke)`.
pub fn absorb_plate_damage(
    host: &mut dyn ServerHost,
    target_player: PlayerRef,
    vest_key: mod_api::ItemKey,
    settings: &ModSettings,
    raw_damage: f32,
    armor_ignore: f32,
    headshot: bool,
) -> (f32, bool) {
    if headshot || raw_damage <= 0.0 {
        return (raw_damage, false);
    }
    let Some(slots) = target_player.inventory_slots(host) else {
        return (raw_damage, false);
    };
    let Some((_, vest_stack)) = slots
        .into_iter()
        .find(|(idx, s)| *idx == CHESTPLATE_SLOT && s.item() == vest_key)
    else {
        return (raw_damage, false);
    };
    let max_hp = max_plate_hp(settings);
    let per = settings.plate_hp_per_plate.max(1);
    let (cur_hp, _) = plate_hp_from_stack(&vest_stack, vest_key, settings).unwrap_or((0, max_hp));
    if cur_hp == 0 {
        return (raw_damage, false);
    }

    let base_abs = settings.plate_base_absorb_fraction.clamp(0.0, 0.95);
    let ap_bypass = settings.plate_ap_bypass_scale.clamp(0.0, 1.0);
    let absorb_frac = (base_abs * (1.0 - armor_ignore.clamp(0.0, 1.0) * ap_bypass)).clamp(0.0, 0.95);
    let wanted_absorb = raw_damage * absorb_frac;
    let actual_absorb = wanted_absorb.min(cur_hp as f32);
    let plate_loss = actual_absorb.ceil() as u16;
    let new_hp = cur_hp.saturating_sub(plate_loss);
    let old_plates = cur_hp.div_ceil(per);
    let new_plates = new_hp.div_ceil(per);
    let broke = new_plates < old_plates;

    if let Some(updated) = make_plate_carrier(host, new_hp, settings) {
        let _ = target_player.update_inventory_slot(host, CHESTPLATE_SLOT, updated);
    }

    let ent = target_player.entity();
    if let (Some(level), Some(pos)) = (ent.level(host), ent.position(host)) {
        if broke {
            level.play_sound(
                host,
                "minecraft:item.shield.break",
                pos,
                SoundSource::Players,
                1.1,
                1.25,
            );
        } else {
            level.play_sound(
                host,
                "minecraft:block.anvil.place",
                pos,
                SoundSource::Players,
                0.45,
                1.75,
            );
        }
    }

    ((raw_damage - actual_absorb).max(0.5), broke)
}
