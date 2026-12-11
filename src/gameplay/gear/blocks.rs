//! Interactive tactical blocks: Ammo Box (`strikeforce:ammo_box`) and Gun Workbench (`strikeforce:gun_workbench`).

use std::sync::OnceLock;

use mod_api::{Hand, ItemKey, PlayerRef, ServerHost, SoundSource, Text, ToClient};

use crate::gameplay::ammo::BulletType;
use crate::gameplay::items::{
    MagItemState, ammo_key_from_stack, gun_key_from_stack, is_rpg_ammo, is_shotgun_ammo,
    mag_state_from_stack, make_ammo_stack, make_ammo_stack_typed, make_mag_stack,
    update_held_gun_state,
};
use crate::pack::GunpackRegistry;
use crate::pack::weapon::FeedMode;

/// - Holding a partial/empty magazine: tops it off to 100% full!
pub fn use_ammo_box(host: &mut dyn ServerHost, reg: &GunpackRegistry, player: PlayerRef) -> bool {
    let held = host
        .living(player.entity())
        .and_then(|l| l.hand_item(host, Hand::Main));
    let Some(stack) = held else {
        let _ = player.tell(
            host,
            Text::literal("[Ammo Box] Hold a firearm or magazine to resupply."),
        );
        return true;
    };

    if let Some(mut mag) = mag_state_from_stack(&stack) {
        mag.rounds = mag.cap;
        if let Some(slot) = player.selected_slot(host)
            && let Some(full) = make_mag_stack(host, &mag)
        {
            let _ = player.update_inventory_slot(host, slot as u32, full);
            play_crate_sound(host, player);
        }
        return true;
    }

    if let Some(gun_key) = gun_key_from_stack(&stack)
        && let Some(id) = reg.find_gun_id(&gun_key)
        && let Some(gun) = reg.gun(id)
    {
        if gun.feed_mode == FeedMode::Shell {
            if reg.settings.ammo_box_shells > 0
                && let Some(shells) = make_ammo_stack(
                    host,
                    &gun.ammo_key,
                    reg.settings.ammo_box_shells,
                    &reg.settings,
                )
            {
                let _ = player.give_stack(host, shells);
            }
        } else {
            let cap = gun.reload.mag_capacity.max(1);
            for _ in 0..reg.settings.ammo_box_mags {
                if let Some(mag_stack) = make_mag_stack(
                    host,
                    &MagItemState {
                        ammo_key: gun.ammo_key.clone(),
                        mag_style: if gun.mag_style.is_empty() {
                            "rifle_stanag".to_string()
                        } else {
                            gun.mag_style.clone()
                        },
                        rounds: cap,
                        cap,
                        rle: String::new(),
                    },
                ) {
                    let _ = player.give_stack(host, mag_stack);
                }
            }
            if reg.settings.ammo_box_loose > 0
                && let Some(loose) = make_ammo_stack(
                    host,
                    &gun.ammo_key,
                    reg.settings.ammo_box_loose,
                    &reg.settings,
                )
            {
                let _ = player.give_stack(host, loose);
            }
        }
        play_crate_sound(host, player);
        return true;
    }

    let _ = player.tell(
        host,
        Text::literal("[Ammo Box] Hold a firearm or magazine to resupply."),
    );
    true
}

/// Handle interacting with a Gun Workbench block (`strikeforce:gun_workbench`):
/// Clears jams on the held gun and notifies the client to open the Weapon Customization screen!
pub fn use_gun_workbench(
    host: &mut dyn ServerHost,
    reg: &GunpackRegistry,
    player: PlayerRef,
    open_wb_chan: Option<&ToClient<Vec<u8>>>,
) -> bool {
    let held = host
        .living(player.entity())
        .and_then(|l| l.hand_item(host, Hand::Main));
    if let Some(stack) = held
        && let Some(gun_key) = gun_key_from_stack(&stack)
        && let Some(id) = reg.find_gun_id(&gun_key)
        && let Some(gun) = reg.gun(id)
    {
        let st = crate::gameplay::items::gun_state_from_stack(&stack);
        let has_mag = st.has_mag.unwrap_or(gun.feed_mode == FeedMode::Shell);
        let cur_mag = st.mag_rounds.unwrap_or(0);
        let chambered = st.chambered.unwrap_or(false);
        // Clean any malfunction/jam on the bench!
        update_held_gun_state(host, player, gun, false, has_mag, cur_mag, chambered, 0, None);
        if let Some(level) = player.entity().level(host)
            && let Some(pos) = player.entity().eye_position(host)
        {
            level.play_sound(
                host,
                "minecraft:block.smithing_table.use",
                pos,
                SoundSource::Blocks,
                0.85,
                1.1,
            );
        }
        if let Some(chan) = open_wb_chan {
            let _ = chan.send(host, player, &vec![1u8]);
        }
        return true;
    }

    // Survival Special-Ammo Crafting: hold any loose ammo in Main Hand + reagent in Offhand & right-click Workbench!
    if reg.settings.enable_survival_crafting
        && let Some(main_stack) = host
            .living(player.entity())
            .and_then(|l| l.hand_item(host, Hand::Main))
        && let Some(ammo_key) = ammo_key_from_stack(&main_stack)
        && !is_rpg_ammo(&ammo_key)
    {
        let off_stack = host
            .living(player.entity())
            .and_then(|l| l.hand_item(host, Hand::Off));
        let is_shell = is_shotgun_ammo(&ammo_key);
        // Resolve & cache reagent `ItemKey`s once (`shell_filter`: Some(true)=shells only, Some(false)=bullets only, None=both).
        static REAGENT_TABLE: OnceLock<Vec<(ItemKey, BulletType, Option<bool>)>> = OnceLock::new();
        let table = REAGENT_TABLE.get_or_init(|| {
            const SPECS: &[(&str, BulletType, Option<bool>)] = &[
                ("minecraft:glowstone_dust", BulletType::Tracer, None),
                ("minecraft:amethyst_shard", BulletType::Ap, Some(false)),
                ("minecraft:flint", BulletType::Hp, Some(false)),
                ("minecraft:white_wool", BulletType::Subsonic, Some(false)),
                ("minecraft:blaze_powder", BulletType::Blaze, None),
                ("minecraft:dragon_breath", BulletType::DragonsBreath, None),
                ("minecraft:iron_ingot", BulletType::Slug, Some(true)),
                ("minecraft:spider_eye", BulletType::TippedPoison, None),
                ("minecraft:snowball", BulletType::TippedSlowness, None),
                ("minecraft:fermented_spider_eye", BulletType::TippedHarming, None),
                ("minecraft:wither_rose", BulletType::TippedWither, None),
                ("minecraft:spectral_arrow", BulletType::TippedSpectral, None),
                ("minecraft:shulker_shell", BulletType::TippedLevitation, None),
                ("minecraft:glistering_melon_slice", BulletType::TippedHealing, None),
            ];
            SPECS
                .iter()
                .filter_map(|&(id, bt, sf)| {
                    let st = host.item_from_snbt(&format!("{{id:\"{id}\",count:1}}"))?;
                    Some((st.item(), bt, sf))
                })
                .collect()
        });
        let target_bt: Option<BulletType> = off_stack.as_ref().and_then(|s| {
            let k = s.item();
            table
                .iter()
                .find(|&&(rk, _, sf)| rk == k && sf.is_none_or(|want_shell| want_shell == is_shell))
                .map(|&(_, bt, _)| bt)
        });
        if let Some(bt) = target_bt
            && let Some(sel_slot) = player.selected_slot(host)
            && let Some(converted) =
                make_ammo_stack_typed(host, &ammo_key, bt, main_stack.count(), &reg.settings)
        {
            let _ = player.update_inventory_slot(host, sel_slot as u32, converted);
            if !player.is_creative(host).unwrap_or(false)
                && let Some(mut off) = off_stack
            {
                let left = off.count().saturating_sub(1);
                if left == 0 {
                    let _ = player.set_inventory_slot(host, 40, None);
                } else {
                    let _ = off.set_count(left);
                    let _ = player.update_inventory_slot(host, 40, off);
                }
            }
            if let Some(level) = player.entity().level(host)
                && let Some(pos) = player.entity().eye_position(host)
            {
                level.play_sound(
                    host,
                    "minecraft:block.smithing_table.use",
                    pos,
                    SoundSource::Blocks,
                    0.9,
                    1.2,
                );
            }
            let _ = player.tell(
                host,
                Text::literal(format!(
                    "[Gun Workbench] Crafted {} {} rounds!",
                    main_stack.count(),
                    bt.short_label()
                )),
            );
            return true;
        }
        let _ = player.tell(
            host,
            Text::literal(
                "[Gun Workbench] Hold a reagent in Offhand to craft special ammo: Glowstone=Tracer, Amethyst=AP, Flint=HP, Wool=Subsonic, Blaze Powder=Blaze, Dragon's Breath=Dragon's Breath, Iron(12g)=Slug, Spider Eye=Poison, Wither Rose=Wither, Spectral Arrow=Spectral, Shulker Shell=Levitation.",
            ),
        );
        return true;
    }

    let _ = player.tell(
        host,
        Text::literal("[Gun Workbench] Hold a firearm to customize attachments, or hold loose ammo + offhand reagent to craft special rounds."),
    );
    true
}

fn play_crate_sound(host: &mut dyn ServerHost, player: PlayerRef) {
    if let Some(level) = player.entity().level(host)
        && let Some(pos) = player.entity().eye_position(host)
    {
        level.play_sound(
            host,
            "minecraft:item.armor.equip_iron",
            pos,
            SoundSource::Blocks,
            0.9,
            1.15,
        );
    }
}
