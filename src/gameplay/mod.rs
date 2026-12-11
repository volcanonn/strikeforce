//! Ready or Not–style tactical firearm state machine.
//!
//! Tracks per-magazine persistent round counts, `+1` chambered round, tactical vs.
//! emergency drop-mag reloads, mag checks (weight estimates), realistic malfunctions
//! (failure-to-feed / stovepipe / failure-to-extract), fire selector, and weapon fouling.

pub mod ammo;
pub mod armor;
pub mod ballistics;
pub mod commands;
pub mod gear;
pub mod items;
pub mod kill_feed;

use std::time::Instant;

use crate::gameplay::ammo::{BulletType, decode_rounds_rle};
use crate::pack::GunpackRegistry;
use crate::pack::weapon::{ActionType, AttachmentStats, FeedMode, FireMode, GunDef, GunId};

/// One physical magazine with its own persistent remaining round count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Magazine {
    pub rounds: u16,
    pub capacity: u16,
}

impl Magazine {
    pub fn full(capacity: u16) -> Self {
        Self {
            rounds: capacity,
            capacity,
        }
    }

    /// Ready or Not–style tactile weight estimate (no arcade exact counter unless desired).
    pub fn weight_label(self) -> &'static str {
        if self.rounds == 0 || self.capacity == 0 {
            return "EMPTY";
        }
        let ratio = (self.rounds as f32) / (self.capacity as f32);
        if ratio > 0.90 {
            "FULL"
        } else if ratio > 0.65 {
            "MORE THAN HALF"
        } else if ratio > 0.45 {
            "ABOUT HALF"
        } else if ratio > 0.20 {
            "LESS THAN HALF"
        } else {
            "NEARLY EMPTY"
        }
    }
}

/// Realistic firearm malfunction types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JamKind {
    None,
    FailureToFeed,
    Stovepipe,
    FailureToExtract,
}

impl JamKind {
    pub const fn to_u8(self) -> u8 {
        match self {
            JamKind::None => 0,
            JamKind::FailureToFeed => 1,
            JamKind::Stovepipe => 2,
            JamKind::FailureToExtract => 3,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => JamKind::FailureToFeed,
            2 => JamKind::Stovepipe,
            3 => JamKind::FailureToExtract,
            _ => JamKind::None,
        }
    }

    #[inline]
    pub const fn is_jammed(self) -> bool {
        !matches!(self, JamKind::None)
    }

    pub const fn label(self) -> &'static str {
        match self {
            JamKind::None => "",
            JamKind::FailureToFeed => "FAILURE TO FEED",
            JamKind::Stovepipe => "STOVEPIPE",
            JamKind::FailureToExtract => "FAILURE TO EXTRACT",
        }
    }
}

/// Active timed action locking the weapon until completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingAction {
    None,
    Draw,
    CycleAction { ejected: bool },
    TacticalReload,
    SpeedReload,
    /// Tube-fed shotgun shell-by-shell interruptible reload (loads 1 shell per cycle; Fire cancels!).
    ShellReload,
    UnloadMag,
    ClearJam,
}

/// Completed action event returned by `TacticalWeaponState::step` so the client can
/// commit inventory ammo/mag swap or unload, eject bolt/pump casings, and persist gun item state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletedAction {
    DrawDone,
    CycleEject,
    CycleDone,
    /// One shell inserted during a tube-fed shotgun's shell-by-shell reload (continues until full or cancelled!).
    ShellLoaded {
        consumed_ammo: u16,
        continuing: bool,
    },
    Reloaded {
        consumed_ammo: u16,
        /// `0` = none (creative/shell), `1` = load/swap mag, `2` = eject/unload mag into inventory,
        /// `3` = emergency speed-reload (drops old mag at player's feet!).
        mag_op: u8,
        had_old_mag: bool,
        old_mag_rounds: u16,
    },
    JamCleared {
        ejected_casing: bool,
    },
}

/// Outcome returned when the player pulls or holds the trigger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FireOutcome {
    /// Weapon is busy (reloading/clearing) or between cyclic RPM shots.
    Busy,
    /// Trigger clicked on Safety, empty chamber, or existing jam.
    DryClick(&'static str),
    /// A new malfunction occurred on this trigger pull!
    Jammed(JamKind),
    /// Round fired successfully! Contains effective spread in degrees.
    Fired { spread_deg: f32 },
}

/// Per-player tactical weapon state (magazines, chamber, jam, fire selector, fouling).
#[derive(Clone, Debug)]
pub struct TacticalWeaponState {
    pub gun_id: Option<GunId>,
    pub chambered: bool,
    pub chamber_btype: Option<BulletType>,
    pub inserted_mag: Option<Magazine>,
    pub inserted_rounds: Vec<BulletType>,
    pub spare_mags: Vec<Magazine>,
    pub spare_mag_rounds: Vec<Vec<BulletType>>,
    pub loose_ammo_btype: BulletType,
    pub creative_mode: bool,
    pub feed_mode: FeedMode,
    pub supports_chamber_round: bool,
    /// Spent shells fired since last reload on break-action shotguns (`0..=2`).
    pub spent_shells: u8,
    pub mag_capacity: u16,
    pub inventory_ammo: u32,
    pub pending_shell_consumes: u32,
    pub last_synced_inv_ammo: u32,
    pub best_inv_mag_rounds: u16,
    pub best_inv_mag_btypes: Vec<BulletType>,
    pub equipped_attachments: Vec<String>,
    pub att_stats: AttachmentStats,
    pub fire_mode: FireMode,
    pub burst_remaining: u8,
    pub jam: JamKind,
    /// Accumulated fouling/heat (`0.0..=1.0`), increases malfunction risk slightly.
    pub fouling: f32,
    pub fire_cooldown: f32,
    pub action: PendingAction,
    pub action_remaining: f32,
    pub action_total: f32,
    /// Seconds remaining to show Ready-or-Not mag-check readout on the HUD.
    pub mag_check_timer: f32,
    last_reload_tap: Option<Instant>,
    rng: u32,
}

impl Default for TacticalWeaponState {
    fn default() -> Self {
        Self {
            gun_id: None,
            chambered: false,
            chamber_btype: None,
            inserted_mag: None,
            inserted_rounds: Vec::new(),
            spare_mags: Vec::new(),
            spare_mag_rounds: Vec::new(),
            loose_ammo_btype: BulletType::Fmj,
            creative_mode: false,
            feed_mode: FeedMode::Mag,
            supports_chamber_round: true,
            spent_shells: 0,
            mag_capacity: 30,
            inventory_ammo: 0,
            pending_shell_consumes: 0,
            last_synced_inv_ammo: 0,
            best_inv_mag_rounds: 0,
            best_inv_mag_btypes: Vec::new(),
            equipped_attachments: Vec::new(),
            att_stats: AttachmentStats::default(),
            fire_mode: FireMode::Semi,
            burst_remaining: 0,
            jam: JamKind::None,
            fouling: 0.0,
            fire_cooldown: 0.0,
            action: PendingAction::None,
            action_remaining: 0.0,
            action_total: 0.0,
            mag_check_timer: 0.0,
            last_reload_tap: None,
            rng: 0x51F1_5EED,
        }
    }
}

impl TacticalWeaponState {
    /// Equip a weapon, restoring persisted ammo/chamber/jam/attachments from its `ItemStack` if present,
    /// and starting the `PendingAction::Draw` lock so the player cannot shoot until fully drawn.
    pub fn equip_gun(
        &mut self,
        reg: &GunpackRegistry,
        gun: &GunDef,
        saved: Option<items::GunItemState>,
        draw_secs: f32,
    ) {
        let equipped: Vec<String> = saved
            .as_ref()
            .map(|s| {
                s.attachments
                    .iter()
                    .filter(|id| gun.allowed_attachments.iter().any(|a| a == *id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let stats = AttachmentStats::compute(
            equipped.iter().filter_map(|id| reg.attachments.get(id)),
        );
        let cap = stats.effective_mag_capacity(gun.reload.mag_capacity).max(1);
        let has_mag = saved
            .as_ref()
            .and_then(|s| s.has_mag)
            .unwrap_or(gun.feed_mode == FeedMode::Shell);
        let rounds = saved
            .as_ref()
            .and_then(|s| s.mag_rounds)
            .map(|r| r.min(cap))
            .unwrap_or(0);
        let chambered = if gun.reload.supports_chamber_round {
            saved.as_ref().and_then(|s| s.chambered).unwrap_or(false)
        } else {
            false
        };
        let jam = saved
            .as_ref()
            .map(|s| JamKind::from_u8(s.jam))
            .unwrap_or(JamKind::None);

        let def_bt = BulletType::default_for_caliber(&gun.ammo_key);
        let mut ins_rounds = if has_mag {
            let mut v = saved
                .as_ref()
                .and_then(|s| s.mag_rle.as_deref())
                .map(|rle| decode_rounds_rle(rle, cap))
                .unwrap_or_default();
            while v.len() < rounds as usize {
                v.push(def_bt);
            }
            v.truncate(rounds as usize);
            v
        } else {
            Vec::new()
        };
        let ch_bt = if chambered {
            saved
                .as_ref()
                .and_then(|s| s.chamber_btype)
                .or_else(|| ins_rounds.last().copied())
                .or(Some(def_bt))
        } else {
            None
        };
        if !has_mag {
            ins_rounds.clear();
        }

        self.gun_id = Some(gun.id);
        self.feed_mode = gun.feed_mode;
        self.supports_chamber_round = gun.reload.supports_chamber_round;
        self.spent_shells = 0;
        self.mag_capacity = cap;
        self.pending_shell_consumes = 0;
        self.loose_ammo_btype = def_bt;
        self.equipped_attachments = equipped;
        self.att_stats = stats;
        self.chambered = chambered;
        self.chamber_btype = ch_bt;
        self.inserted_rounds = ins_rounds;
        self.inserted_mag = if has_mag {
            Some(Magazine {
                rounds,
                capacity: cap,
            })
        } else {
            None
        };
        if self.creative_mode {
            self.spare_mags = vec![Magazine::full(cap); 4];
            self.spare_mag_rounds = vec![vec![def_bt; cap as usize]; 4];
        }
        self.fire_mode = gun.fire.modes.default_mode();
        self.burst_remaining = 0;
        self.jam = jam;
        self.fouling = 0.0;
        self.fire_cooldown = 0.0;
        let d = draw_secs.max(0.05);
        self.action = PendingAction::Draw;
        self.action_remaining = d;
        self.action_total = d;
        self.mag_check_timer = 1.8;
    }

    /// Recompute combined `AttachmentStats` and resize magazine capacities after changing attachments.
    pub fn recompute_attachments(&mut self, reg: &GunpackRegistry, gun: &GunDef) {
        self.att_stats = AttachmentStats::compute(
            self.equipped_attachments
                .iter()
                .filter_map(|id| reg.attachments.get(id)),
        );
        let cap = self
            .att_stats
            .effective_mag_capacity(gun.reload.mag_capacity)
            .max(1);
        self.mag_capacity = cap;
        if let Some(m) = self.inserted_mag.as_mut() {
            // Never silently destroy loaded rounds when swapping off an Extended Mag — keep the
            // currently inserted magazine's loaded rounds intact until fired or unloaded!
            m.capacity = cap.max(m.rounds);
        }
        if self.creative_mode {
            self.spare_mags = vec![Magazine::full(cap); 4];
        }
    }

    /// Synchronize spare magazines displayed on the HUD with the player's actual inventory
    /// (`inv_mags` physical magazine items for `FeedMode::Mag`, or `inv_ammo` loose shells for
    /// `FeedMode::Shell`) — or infinite reserve mags in Creative.
    pub fn sync_inventory_ammo(
        &mut self,
        gun: &GunDef,
        is_creative: bool,
        inv_ammo: u32,
        loose_bt: BulletType,
        inv_mags: &[(u16, Vec<BulletType>)],
    ) {
        self.creative_mode = is_creative;
        self.feed_mode = gun.feed_mode;
        self.loose_ammo_btype = loose_bt;
        if inv_ammo < self.last_synced_inv_ammo {
            let delta = self.last_synced_inv_ammo - inv_ammo;
            self.pending_shell_consumes = self.pending_shell_consumes.saturating_sub(delta);
        } else if self.action != PendingAction::ShellReload {
            self.pending_shell_consumes = 0;
        }
        self.last_synced_inv_ammo = inv_ammo;
        self.inventory_ammo = inv_ammo.saturating_sub(self.pending_shell_consumes);
        if let Some((r, bts)) = inv_mags.iter().max_by_key(|(r, _)| *r) {
            self.best_inv_mag_rounds = *r;
            self.best_inv_mag_btypes = bts.clone();
        } else {
            self.best_inv_mag_rounds = 0;
            self.best_inv_mag_btypes.clear();
        }
        let cap = gun.reload.mag_capacity.max(1);
        let eff_cap = self.att_stats.effective_mag_capacity(cap).max(1);
        self.mag_capacity = eff_cap;
        if is_creative {
            self.spare_mags = vec![Magazine::full(eff_cap); 4];
            self.spare_mag_rounds = vec![vec![loose_bt; eff_cap as usize]; 4];
            return;
        }
        self.spare_mags.clear();
        self.spare_mag_rounds.clear();
        if gun.feed_mode == FeedMode::Mag {
            for (rounds, bts) in inv_mags.iter().take(8) {
                let r = (*rounds).min(eff_cap);
                self.spare_mags.push(Magazine {
                    rounds: r,
                    capacity: eff_cap,
                });
                let mut v = bts.clone();
                v.truncate(r as usize);
                self.spare_mag_rounds.push(v);
            }
        } else {
            let cap_u32 = eff_cap as u32;
            let full = (self.inventory_ammo / cap_u32).min(8) as usize;
            let rem = (self.inventory_ammo % cap_u32) as u16;
            for _ in 0..full {
                self.spare_mags.push(Magazine::full(eff_cap));
                self.spare_mag_rounds.push(vec![loose_bt; eff_cap as usize]);
            }
            if rem > 0 && self.spare_mags.len() < 8 {
                self.spare_mags.push(Magazine {
                    rounds: rem,
                    capacity: eff_cap,
                });
                self.spare_mag_rounds.push(vec![loose_bt; rem as usize]);
            }
        }
    }

    /// Cancel any in-progress draw/reload/clear-jam action (called when switching away from a gun).
    pub fn cancel_action(&mut self) {
        self.action = PendingAction::None;
        self.action_remaining = 0.0;
        self.action_total = 0.0;
        self.burst_remaining = 0;
        self.fire_cooldown = 0.0;
    }

    /// Advance timers and complete any finished draw, reload, or jam-clear action.
    pub fn step(
        &mut self,
        dt_secs: f32,
        settings: &crate::pack::weapon::ModSettings,
    ) -> Option<CompletedAction> {
        self.fire_cooldown = (self.fire_cooldown - dt_secs).max(0.0);
        self.mag_check_timer = (self.mag_check_timer - dt_secs).max(0.0);
        // Fouling cools slowly over time (configurable via `settings.json`).
        self.fouling = (self.fouling - dt_secs * settings.fouling_cool_per_sec).max(0.0);

        if self.action != PendingAction::None {
            self.action_remaining -= dt_secs;
            // Eject brass casing / red 12g shotgun shell right at the midpoint of bolt/pump cycling!
            if let PendingAction::CycleAction { ejected } = &mut self.action
                && !*ejected
                && self.action_remaining <= self.action_total * 0.55
            {
                *ejected = true;
                return Some(CompletedAction::CycleEject);
            }
            if self.action_remaining <= 0.0 {
                let done = self.action;
                self.action = PendingAction::None;
                self.action_remaining = 0.0;
                self.action_total = 0.0;
                return self.finish_action(done, settings);
            }
        }
        None
    }

    fn finish_action(
        &mut self,
        done: PendingAction,
        settings: &crate::pack::weapon::ModSettings,
    ) -> Option<CompletedAction> {
        self.fire_cooldown = 0.0;
        self.burst_remaining = 0;
        match done {
            PendingAction::None => None,
            PendingAction::Draw => Some(CompletedAction::DrawDone),
            PendingAction::CycleAction { .. } => {
                // Chamber the next round at the end of the bolt/pump stroke ONLY on closed-bolt guns!
                if self.supports_chamber_round
                    && !self.chambered
                    && let Some(m) = self.inserted_mag.as_mut()
                    && m.rounds > 0
                {
                    m.rounds -= 1;
                    self.chambered = true;
                    self.chamber_btype = self
                        .inserted_rounds
                        .pop()
                        .or(Some(self.loose_ammo_btype));
                }
                Some(CompletedAction::CycleDone)
            }
            PendingAction::TacticalReload | PendingAction::SpeedReload => {
                let is_speed = matches!(done, PendingAction::SpeedReload);
                let cap = self.mag_capacity.max(1);
                let had_old_mag = self.inserted_mag.is_some();
                let old_rounds = self.inserted_mag.map(|m| m.rounds).unwrap_or(0);
                let (consumed, mag_op, old_mag_rounds) = if self.creative_mode {
                    self.inserted_mag = Some(Magazine::full(cap));
                    self.inserted_rounds = vec![self.loose_ammo_btype; cap as usize];
                    (0, 0, 0)
                } else if self.feed_mode == FeedMode::Mag {
                    // Physical magazine load/swap:
                    // - `mag_op = 1`: Tactical reload swaps old mag neatly into inventory pocket.
                    // - `mag_op = 3`: Emergency Speed Reload drops old mag at your feet for faster reload!
                    let loaded = self.best_inv_mag_rounds.min(cap);
                    self.inserted_mag = Some(Magazine {
                        rounds: loaded,
                        capacity: cap,
                    });
                    let mut v = self.best_inv_mag_btypes.clone();
                    while v.len() < loaded as usize {
                        v.push(self.loose_ammo_btype);
                    }
                    v.truncate(loaded as usize);
                    self.inserted_rounds = v;
                    (0, if is_speed && had_old_mag { 3 } else { 1 }, old_rounds)
                } else {
                    // Loose-fed reload (break-action shotgun, revolver cylinder, RPG-7 launcher).
                    let need_mag = cap.saturating_sub(old_rounds);
                    let avail = self.inventory_ammo.min(u16::MAX as u32) as u16;
                    let take = need_mag.min(avail);
                    self.inserted_mag = Some(Magazine {
                        rounds: (old_rounds + take).min(cap),
                        capacity: cap,
                    });
                    for _ in 0..take {
                        if self.inserted_rounds.len() < cap as usize {
                            self.inserted_rounds.push(self.loose_ammo_btype);
                        }
                    }
                    self.inventory_ammo = self.inventory_ammo.saturating_sub(take as u32);
                    (take, 0, 0)
                };
                self.jam = JamKind::None;
                self.spent_shells = 0;
                // True +1 chambering rule ONLY on closed-bolt firearms (`supports_chamber_round == true`)!
                // Open-bolt SMGs/LMGs/AA-12, revolvers, break-action shotguns, and RPG-7 never get +1!
                if self.supports_chamber_round
                    && !self.chambered
                    && let Some(m) = self.inserted_mag.as_mut()
                    && m.rounds > 0
                {
                    m.rounds -= 1;
                    self.chambered = true;
                    self.chamber_btype = self
                        .inserted_rounds
                        .pop()
                        .or(Some(self.loose_ammo_btype));
                }
                self.mag_check_timer = 2.0;
                Some(CompletedAction::Reloaded {
                    consumed_ammo: consumed,
                    mag_op,
                    had_old_mag,
                    old_mag_rounds,
                })
            }
            PendingAction::ShellReload => {
                // Insert exactly 1 shell into the chamber (if closed-bolt & empty) or internal tube!
                let cap = self.mag_capacity.max(1);
                let mut cur_rounds = self.inserted_mag.map(|m| m.rounds).unwrap_or(0);
                let need_chamber = self.supports_chamber_round && !self.chambered;
                let consumed = if self.creative_mode {
                    if need_chamber {
                        self.chambered = true;
                        self.chamber_btype = Some(self.loose_ammo_btype);
                    } else if cur_rounds < cap {
                        cur_rounds += 1;
                        self.inserted_rounds.push(self.loose_ammo_btype);
                    }
                    0
                } else if self.inventory_ammo > 0 {
                    if need_chamber {
                        self.chambered = true;
                        self.chamber_btype = Some(self.loose_ammo_btype);
                        self.inventory_ammo -= 1;
                        self.pending_shell_consumes += 1;
                        1
                    } else if cur_rounds < cap {
                        cur_rounds += 1;
                        self.inserted_rounds.push(self.loose_ammo_btype);
                        self.inventory_ammo -= 1;
                        self.pending_shell_consumes += 1;
                        1
                    } else {
                        0
                    }
                } else {
                    0
                };
                self.inserted_mag = Some(Magazine {
                    rounds: cur_rounds.min(cap),
                    capacity: cap,
                });
                self.jam = JamKind::None;
                let still_need_chamber = self.supports_chamber_round && !self.chambered;
                let can_continue = (cur_rounds < cap || still_need_chamber)
                    && (self.creative_mode || self.inventory_ammo > 0);
                if can_continue {
                    let shell_dur = (settings.shell_reload_secs / self.att_stats.reload_speed_scale)
                        .max(0.05);
                    self.action = PendingAction::ShellReload;
                    self.action_remaining = shell_dur;
                    self.action_total = shell_dur;
                }
                self.mag_check_timer = 1.6;
                Some(CompletedAction::ShellLoaded {
                    consumed_ammo: consumed,
                    continuing: can_continue,
                })
            }
            PendingAction::UnloadMag => {
                // Eject the currently inserted magazine into the player's inventory while keeping
                // any chambered round (`+1`) independently in the chamber!
                let old_mag = self.inserted_mag.take();
                self.inserted_rounds.clear();
                let had_old_mag = old_mag.is_some();
                let old_mag_rounds = old_mag.map(|m| m.rounds).unwrap_or(0);
                self.mag_check_timer = 2.0;
                Some(CompletedAction::Reloaded {
                    consumed_ammo: 0,
                    mag_op: if had_old_mag && !self.creative_mode { 2 } else { 0 },
                    had_old_mag,
                    old_mag_rounds,
                })
            }
            PendingAction::ClearJam => {
                let prev_jam = self.jam;
                self.jam = JamKind::None;
                self.fouling *= 0.65;
                // Tap-Rack ejects the jammed casing/round and chambers a fresh round from the magazine!
                let mut ejected_casing = false;
                if matches!(prev_jam, JamKind::Stovepipe | JamKind::FailureToExtract) {
                    ejected_casing = true;
                    if self.supports_chamber_round && !self.creative_mode {
                        self.chambered = false;
                        self.chamber_btype = None;
                    }
                }
                if self.supports_chamber_round
                    && !self.chambered
                    && let Some(m) = self.inserted_mag.as_mut()
                    && m.rounds > 0
                {
                    m.rounds -= 1;
                    self.chambered = true;
                    self.chamber_btype = self
                        .inserted_rounds
                        .pop()
                        .or(Some(self.loose_ammo_btype));
                }
                Some(CompletedAction::JamCleared { ejected_casing })
            }
        }
    }

    /// Attempt to fire one shot (respecting fire mode, RPM, closed/open bolt chambering, movement spread, and jam probability).
    /// Pulling the trigger during a tube-fed shotgun's `ShellReload` immediately interrupts loading!
    pub fn try_fire(
        &mut self,
        gun: &GunDef,
        settings: &crate::pack::weapon::ModSettings,
        ads_alpha: f32,
        move_speed: f32,
        trigger_just_pressed: bool,
    ) -> FireOutcome {
        let ready_to_fire = if self.supports_chamber_round {
            self.chambered
        } else {
            self.inserted_mag.is_some_and(|m| m.rounds > 0)
        };
        if self.action == PendingAction::ShellReload
            && trigger_just_pressed
            && (ready_to_fire || self.creative_mode)
        {
            self.action = PendingAction::None;
            self.action_remaining = 0.0;
            self.action_total = 0.0;
        }
        if self.action != PendingAction::None || self.fire_cooldown > 0.0 {
            return FireOutcome::Busy;
        }
        if self.fire_mode == FireMode::Safe {
            if trigger_just_pressed {
                return FireOutcome::DryClick("SAFE");
            }
            return FireOutcome::Busy;
        }
        if self.jam.is_jammed() {
            if trigger_just_pressed {
                return FireOutcome::DryClick("JAMMED");
            }
            return FireOutcome::Busy;
        }

        // Enforce Semi / Burst / Auto trigger semantics.
        match self.fire_mode {
            FireMode::Semi => {
                if !trigger_just_pressed {
                    return FireOutcome::Busy;
                }
            }
            FireMode::Burst => {
                if trigger_just_pressed {
                    self.burst_remaining = gun.fire.burst_count.max(2);
                }
                if self.burst_remaining == 0 {
                    return FireOutcome::Busy;
                }
            }
            FireMode::Auto => {}
            FireMode::Safe => return FireOutcome::Busy,
        }

        if !ready_to_fire && !self.creative_mode {
            // If a bolt-action or pump-action weapon was swapped mid-cycle (leaving chamber empty with
            // rounds still in the mag/tube), pulling the trigger smoothly cycles the bolt/pump to chamber!
            if trigger_just_pressed
                && self.supports_chamber_round
                && matches!(gun.action_type, ActionType::Bolt | ActionType::Pump)
                && self.inserted_mag.is_some_and(|m| m.rounds > 0)
            {
                let cycle_secs = if gun.action_type == ActionType::Bolt {
                    settings.bolt_cycle_secs
                } else {
                    settings.pump_cycle_secs
                };
                self.action = PendingAction::CycleAction { ejected: true };
                self.action_remaining = cycle_secs;
                self.action_total = cycle_secs;
                return FireOutcome::Busy;
            }
            if trigger_just_pressed {
                return FireOutcome::DryClick("EMPTY");
            }
            self.burst_remaining = 0;
            return FireOutcome::Busy;
        }

        // Revolvers, break-action shotguns, and single-shot rocket launchers never suffer semi-auto stovepipe/FTE jams!
        let can_jam = !matches!(gun.action_type, ActionType::Break | ActionType::Revolver)
            && gun.ballistics.explosive_radius <= 0.1;
        if can_jam {
            let jam_prob = ((gun.jam.base_jam_chance + self.fouling * gun.jam.heat_jam_scale)
                * self.att_stats.jam_chance_scale)
            .min(settings.max_jam_chance);
            let roll = self.next_f32();
            if roll < jam_prob {
                let kind = match self.next_u32() % 3 {
                    0 => JamKind::Stovepipe,
                    1 => JamKind::FailureToFeed,
                    _ => JamKind::FailureToExtract,
                };
                self.jam = kind;
                self.burst_remaining = 0;
                self.fire_cooldown = 0.25;
                return FireOutcome::Jammed(kind);
            }
        }

        // Fire the round!
        // - Closed-bolt (`supports_chamber_round`): fires chambered round and strips next from mag (Auto) or waits for Bolt/Pump cycle.
        // - Open-bolt / Revolver / Break-action / RPG-7 (`!supports_chamber_round`): fires directly from `inserted_mag` (zero +1!).
        if !self.creative_mode {
            if self.supports_chamber_round {
                self.chambered = false;
                self.chamber_btype = None;
                if matches!(gun.action_type, ActionType::Auto)
                    && let Some(m) = self.inserted_mag.as_mut()
                    && m.rounds > 0
                {
                    m.rounds -= 1;
                    self.chambered = true;
                    self.chamber_btype = self
                        .inserted_rounds
                        .pop()
                        .or(Some(self.loose_ammo_btype));
                }
            } else if let Some(m) = self.inserted_mag.as_mut()
                && m.rounds > 0
            {
                m.rounds -= 1;
                let _ = self.inserted_rounds.pop();
            }
        }
        if gun.action_type == ActionType::Break {
            self.spent_shells = self.spent_shells.saturating_add(1).min(self.mag_capacity.min(2) as u8);
        }
        if matches!(gun.action_type, ActionType::Bolt | ActionType::Pump) {
            let cycle_secs = match gun.action_type {
                ActionType::Bolt => settings.bolt_cycle_secs,
                ActionType::Pump => settings.pump_cycle_secs,
                _ => 0.0,
            };
            self.action = PendingAction::CycleAction { ejected: false };
            self.action_remaining = cycle_secs;
            self.action_total = cycle_secs;
        }
        if self.burst_remaining > 0 {
            self.burst_remaining -= 1;
        }

        self.fouling =
            (self.fouling + settings.fouling_per_shot * self.att_stats.fouling_scale).min(1.0);
        self.fire_cooldown = 60.0 / gun.fire.rpm.max(1.0);

        let hip_spread = gun.fire.hipfire_spread * self.att_stats.hipfire_spread_scale;
        let ads_spread = gun.fire.ads_spread * self.att_stats.ads_spread_scale;
        // Real movement inaccuracy penalty when walking/sprinting (damped while ADS).
        let move_factor = (move_speed / 4.3).clamp(0.0, 1.5);
        let move_pen = gun.fire.move_inaccuracy * move_factor * (1.0 - ads_alpha * 0.55);
        let spread_deg = (hip_spread * (1.0 - ads_alpha) + ads_spread * ads_alpha) + move_pen;
        FireOutcome::Fired { spread_deg }
    }

    /// Check whether a reload can start and whether this press is a double-tap speed reload.
    /// Does not commit the reload yet so the caller can start the animation and pass its
    /// exact clip duration into `commit_reload`.
    pub fn peek_reload(&mut self, gun: &GunDef) -> Option<(bool, bool)> {
        if self.action != PendingAction::None || self.jam.is_jammed() {
            return None;
        }
        let cap = self
            .att_stats
            .effective_mag_capacity(gun.reload.mag_capacity)
            .max(1);
        let cur_rounds = self.inserted_mag.map(|m| m.rounds).unwrap_or(0);
        let full = if self.supports_chamber_round {
            self.inserted_mag.is_some() && cur_rounds >= cap && self.chambered
        } else {
            self.inserted_mag.is_some() && cur_rounds >= cap
        };
        if full {
            return None;
        }
        if !self.creative_mode {
            if gun.feed_mode == FeedMode::Mag {
                if self.best_inv_mag_rounds == 0 {
                    return None;
                }
            } else if self.inventory_ammo == 0 {
                return None;
            }
        }
        let now = Instant::now();
        let is_double_tap = self
            .last_reload_tap
            .is_some_and(|t| now.duration_since(t).as_secs_f32() <= 0.35);
        self.last_reload_tap = Some(now);
        let is_empty = if self.supports_chamber_round {
            !self.chambered
        } else {
            cur_rounds == 0
        };
        Some((is_double_tap, is_empty))
    }

    /// Start a reload locked to the exact `anim_duration_secs` (or gun JSON fallback)
    /// so the Minecraft cooldown ends at the exact moment the gun returns to rest!
    pub fn start_reload(
        &mut self,
        gun: &GunDef,
        settings: &crate::pack::weapon::ModSettings,
        is_speed: bool,
        empty_chamber: bool,
        anim_duration_secs: Option<f32>,
    ) -> i32 {
        let base_ticks = if empty_chamber {
            gun.reload.empty_reload_ticks
        } else {
            gun.reload.tactical_reload_ticks
        };
        let fallback_dur = ((base_ticks.max(1) as f32) / 20.0
            * if is_speed {
                gun.reload.speed_reload_scale.max(0.05)
            } else {
                1.0
            })
            / self.att_stats.reload_speed_scale;
        let duration = anim_duration_secs
            .filter(|&d| d > 0.05)
            .unwrap_or(fallback_dur)
            .max(0.05);

        // Shell-by-shell interruptible reload applies ONLY to multi-round tube-fed shotguns,
        // NOT break-action shotguns, revolvers, or single-shot launchers (`mag_capacity <= 1`)!
        if gun.feed_mode == FeedMode::Shell
            && gun.reload.mag_capacity > 1
            && !matches!(gun.action_type, ActionType::Break | ActionType::Revolver)
        {
            let shell_dur =
                (settings.shell_reload_secs / self.att_stats.reload_speed_scale).max(0.05);
            self.action = PendingAction::ShellReload;
            self.action_remaining = shell_dur;
            self.action_total = shell_dur;
            return (shell_dur * 20.0).ceil() as i32;
        }
        if is_speed {
            self.action = PendingAction::SpeedReload;
        } else {
            self.action = PendingAction::TacticalReload;
        }
        self.action_remaining = duration;
        self.action_total = duration;
        (duration * 20.0).ceil() as i32
    }

    /// Start unloading/ejecting the currently inserted magazine into inventory (independent of the chambered round!).
    pub fn start_unload(
        &mut self,
        gun: &GunDef,
        settings: &crate::pack::weapon::ModSettings,
    ) -> Option<i32> {
        if self.action != PendingAction::None
            || gun.feed_mode != FeedMode::Mag
            || self.inserted_mag.is_none()
        {
            return None;
        }
        let duration = settings.unload_secs;
        self.action = PendingAction::UnloadMag;
        self.action_remaining = duration;
        self.action_total = duration;
        Some((duration * 20.0).ceil() as i32)
    }

    /// Initiate Ready or Not malfunction clearing (tap-rack), synced to `anim_duration_secs`.
    pub fn start_clear_jam(&mut self, gun: &GunDef, anim_duration_secs: Option<f32>) -> Option<i32> {
        if !self.jam.is_jammed() || self.action != PendingAction::None {
            return None;
        }
        let fallback_dur = (gun.jam.clear_jam_ticks.max(1) as f32) / 20.0;
        let duration = anim_duration_secs
            .filter(|&d| d > 0.05)
            .unwrap_or(fallback_dur)
            .max(0.05);
        self.action = PendingAction::ClearJam;
        self.action_remaining = duration;
        self.action_total = duration;
        Some((duration * 20.0).ceil() as i32)
    }

    /// Trigger a Ready or Not magazine check (reveals weight estimate on HUD for 2.6 s).
    pub fn request_mag_check(&mut self) {
        self.mag_check_timer = 2.6;
    }

    /// Cycle through the gun's supported fire modes (`Safe -> Semi -> Burst -> Auto`).
    pub fn cycle_fire_mode(&mut self, gun: &GunDef) -> FireMode {
        let order = [FireMode::Semi, FireMode::Burst, FireMode::Auto, FireMode::Safe];
        let cur_idx = order.iter().position(|&m| m == self.fire_mode).unwrap_or(0);
        for step in 1..=order.len() {
            let candidate = order[(cur_idx + step) % order.len()];
            if gun.fire.modes.contains(candidate) {
                self.fire_mode = candidate;
                self.burst_remaining = 0;
                self.mag_check_timer = 1.6;
                return candidate;
            }
        }
        self.fire_mode
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() as f32) / (u32::MAX as f32)
    }
}
