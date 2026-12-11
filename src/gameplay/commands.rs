//! Native Horizon `/strikeforce` OP command suite (permission level >= 2):
//! - `/strikeforce config get <key>`
//! - `/strikeforce config set <key> <value>` (persists to `settings.json` + broadcasts live to all clients!)
//! - `/strikeforce config reload` (reloads `settings.json`, `attachments.json`, `weapons.json` + syncs clients!)
//! - `/strikeforce ammo set <type>` (converts held loose ammo, magazine, or loaded gun to a `BulletType`!)

use mod_api::{
    Command, CommandArgumentValue, CommandSource, Flow, Hand, RunModCommandEvent, ServerHost, Text,
    ToClient,
};

use crate::gameplay::ammo::{BulletType, encode_rounds_rle};
use crate::gameplay::items::{
    ammo_key_from_stack, gun_key_from_stack, gun_state_from_stack, mag_state_from_stack,
    make_ammo_stack_typed, make_mag_stack, update_held_gun_state_typed,
};
use crate::pack::config::{get_setting_value, set_setting_value};

/// Register all `/strikeforce` OP commands into Horizon's native Brigadier command tree.
pub fn register_strikeforce_commands(commands: &mut Vec<Command>) {
    commands.extend([
        Command::op("strikeforce config get <key:word>", 2),
        Command::op("strikeforce config set <key:word> <value:text>", 2),
        Command::op("strikeforce config reload", 2),
        Command::op("strikeforce ammo set <type:word>", 2),
    ]);
}

fn parse_bullet_type_arg(raw: &str) -> Option<BulletType> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fmj" | "normal" | "standard" => Some(BulletType::Fmj),
        "tracer" => Some(BulletType::Tracer),
        "ap" | "armor_piercing" => Some(BulletType::Ap),
        "hp" | "hollow_point" => Some(BulletType::Hp),
        "subsonic" | "sub" => Some(BulletType::Subsonic),
        "blaze" | "fire" | "incendiary" => Some(BulletType::Blaze),
        "dragons_breath" | "dragon" | "acid" => Some(BulletType::DragonsBreath),
        "buckshot" | "buck" => Some(BulletType::Buckshot),
        "slug" => Some(BulletType::Slug),
        "poison" => Some(BulletType::TippedPoison),
        "slowness" | "slow" => Some(BulletType::TippedSlowness),
        "weakness" | "weak" => Some(BulletType::TippedWeakness),
        "wither" => Some(BulletType::TippedWither),
        "spectral" | "glowing" => Some(BulletType::TippedSpectral),
        "levitation" | "levitate" => Some(BulletType::TippedLevitation),
        "harming" | "harm" => Some(BulletType::TippedHarming),
        "healing" | "heal" => Some(BulletType::TippedHealing),
        _ => None,
    }
}

/// Handle a parsed `/strikeforce ...` command invocation on the server.
pub fn run_strikeforce_command(
    host: &mut dyn ServerHost,
    event: &mut RunModCommandEvent<'_>,
    config_sync_chan: Option<&ToClient<Vec<u8>>>,
) -> Flow {
    let lits = &event.command.literals;
    if lits.first().map(String::as_str) != Some("strikeforce") {
        return Flow::Continue;
    }
    let sub1 = lits.get(1).map(String::as_str).unwrap_or("");
    let sub2 = lits.get(2).map(String::as_str).unwrap_or("");

    let arg_str = |name: &str| -> Option<String> {
        match event.command.argument(name) {
            Some(CommandArgumentValue::String(s)) => Some(s.clone()),
            _ => None,
        }
    };

    match (sub1, sub2) {
        ("config", "get") => {
            let key = arg_str("key").unwrap_or_default();
            let reg = crate::registry();
            if let Some(val) = get_setting_value(&reg.settings, &key) {
                let _ = host
                    .commands()
                    .feedback(Text::literal(format!("[Strike Force] {key} = {val}")));
            } else {
                let _ = host.commands().feedback(Text::literal(format!(
                    "[Strike Force] Unknown setting key '{key}'."
                )));
            }
            Flow::Cancel
        }
        ("config", "set") => {
            let key = arg_str("key").unwrap_or_default();
            let val = arg_str("value").unwrap_or_default();
            let mut settings = crate::registry().settings.clone();
            match set_setting_value(&mut settings, &key, &val) {
                Ok(canonical) => {
                    let compressed = crate::apply_server_settings_and_save(settings);
                    if let (Some(chan), Some(payload)) = (config_sync_chan, compressed) {
                        let _ = chan.send_to_all(host, &payload);
                    }
                    let _ = host.commands().feedback(Text::literal(format!(
                        "[Strike Force] Set {key} = {canonical} (saved & synced to all players)."
                    )));
                }
                Err(err) => {
                    let _ = host
                        .commands()
                        .feedback(Text::literal(format!("[Strike Force] Error: {err}")));
                }
            }
            Flow::Cancel
        }
        ("config", "reload") => {
            let compressed = crate::reload_server_config_from_disk();
            if let (Some(chan), Some(payload)) = (config_sync_chan, compressed) {
                let _ = chan.send_to_all(host, &payload);
            }
            let _ = host.commands().feedback(Text::literal(
                "[Strike Force] Reloaded settings.json, attachments.json, and weapons.json (synced to all players).",
            ));
            Flow::Cancel
        }
        ("ammo", "set") => {
            let CommandSource::Player { player, .. } = &event.source else {
                let _ = host.commands().feedback(Text::literal(
                    "[Strike Force] /strikeforce ammo set must be run by a player.",
                ));
                return Flow::Cancel;
            };
            let player = *player;
            let raw_type = arg_str("type").unwrap_or_default();
            let Some(bt) = parse_bullet_type_arg(&raw_type) else {
                let _ = host.commands().feedback(Text::literal(
                    "[Strike Force] Unknown bullet type. Try: fmj, tracer, ap, hp, subsonic, blaze, dragons_breath, buckshot, slug, poison, slowness, weakness, wither, spectral, levitation, harming, healing",
                ));
                return Flow::Cancel;
            };
            let Some(slot) = player.selected_slot(host) else {
                return Flow::Cancel;
            };
            let Some(held) = host
                .living(player.entity())
                .and_then(|l| l.hand_item(host, Hand::Main))
            else {
                let _ = host.commands().feedback(Text::literal(
                    "[Strike Force] Hold loose ammo, a magazine, or a loaded firearm in your main hand.",
                ));
                return Flow::Cancel;
            };
            let reg = crate::registry();
            if let Some(ammo_key) = ammo_key_from_stack(&held) {
                if let Some(updated) =
                    make_ammo_stack_typed(host, &ammo_key, bt, held.count(), &reg.settings)
                {
                    let _ = player.update_inventory_slot(host, slot as u32, updated);
                    let _ = host.commands().feedback(Text::literal(format!(
                        "[Strike Force] Converted held ammo stack to {}.",
                        bt.short_label()
                    )));
                }
            } else if let Some(mut mag) = mag_state_from_stack(&held) {
                mag.rle = encode_rounds_rle(&vec![bt; mag.rounds as usize]);
                if let Some(updated) = make_mag_stack(host, &mag) {
                    let _ = player.update_inventory_slot(host, slot as u32, updated);
                    let _ = host.commands().feedback(Text::literal(format!(
                        "[Strike Force] Loaded {}x {} into held magazine.",
                        mag.rounds,
                        bt.short_label()
                    )));
                }
            } else if let Some(gun_key) = gun_key_from_stack(&held)
                && let Some(gid) = reg.find_gun_id(&gun_key)
                && let Some(gun) = reg.gun(gid)
            {
                let st = gun_state_from_stack(&held);
                let has_mag = st.has_mag.unwrap_or(true);
                let rounds = st.mag_rounds.unwrap_or(gun.reload.mag_capacity);
                let ch = st.chambered.unwrap_or(gun.reload.supports_chamber_round);
                let rle = encode_rounds_rle(&vec![bt; rounds as usize]);
                update_held_gun_state_typed(
                    host,
                    player,
                    gun,
                    false,
                    has_mag,
                    rounds,
                    Some(rle),
                    ch,
                    if ch { Some(bt) } else { None },
                    st.jam,
                    None,
                );
                let _ = host.commands().feedback(Text::literal(format!(
                    "[Strike Force] Set held {} rounds to {}.",
                    gun.display_name,
                    bt.short_label()
                )));
            } else {
                let _ = host.commands().feedback(Text::literal(
                    "[Strike Force] Hold loose ammo, a magazine, or a firearm in your main hand.",
                ));
            }
            Flow::Cancel
        }
        _ => Flow::Continue,
    }
}
