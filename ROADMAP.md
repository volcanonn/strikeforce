# Minecraft: Strike Force — Development Roadmap

This roadmap tracks the evolution of **Minecraft: Strike Force** (`strikeforce`) from its Phase 1 rebrand & core tactical engine into a complete Blockbench-native, multiplayer-ready tactical combat mod for Horizon.

---

## Phase 1 — Rebrand, Core Feel & Ordnance *(Completed)*
- [x] Full rebrand & namespace migration to **`Minecraft: Strike Force`** (`strikeforce:*`, `config/strikeforce/`).
- [x] Clean GitHub-ready repository (`README.md`, `ROADMAP.md`, `.gitignore`, zero bundled third-party assets).
- [x] Configurable stack sizes in `settings.json` (`ammo_stack_size: 16`, `shotgun_shell_stack_size: 16`, `rpg_rocket_stack_size: 1`, `throwable_stack_size: 4`) + `stack_overflow_policy` (`truncate` / `keep` / `split_or_drop`).
- [x] Optics-only sniper scoping — snipers work identically to all other firearms (iron sights stay in 3D ADS; optical scope overlay activates only with magnified optics).
- [x] Non-overlapping Minecraft voxel-block circular scope aperture (zero darker seam lines).
- [x] First-person throwing swing animation for all throwables (Frag, Flashbang, Smoke, Decoy, Molotov).
- [x] Molotov configurable trail delay (`molotov_trail_delay_ticks: 5` = 0.25s so flying flames never block your view) and configurable fire arc lifetime (`molotov_arc_max_ticks: 14`).
- [x] Real 3D flying **RPG-7** rocket warhead (`rpg7_rocket.json` + procedural fallback) with flame & billowing smoke tail exhaust.

---

## Phase 2 — Per-Bullet Magazine System, Special & Minecraft-Native Ammo, IR/NVG & Crafting *(Completed)*
- [x] **Compressed Per-Bullet Magazine Storage (LIFO)**:
  - Compact RLE encoding (`mag_rle`) inside `minecraft:custom_data` so every single round in a magazine or shotgun tube remembers its exact bullet type without NBT bloat (e.g., load 25 FMJ + 5 Tracer at the bottom of a mag).
- [x] **Real-World Special Ammo Types**:
  - `FMJ` (Standard), `Tracer` (glowing flight streak), `AP` (Armor-Piercing), `HP` (Hollow Point — high flesh damage, low pen), `Subsonic` (slower, heavier drop, quieter report, configurable stealth trail via `enable_subsonic_trails`), `Blaze` (incendiary / real-world "Dragon's Breath" shells & API rifle rounds), `Buckshot`, `Slug`.
- [x] **Minecraft-Native Special Ammo Types**:
  - **Dragon's Breath**: Spawns a short-lived purple ender-acid lingering cloud on impact.
  - **Tipped / Potion-Coated Rounds**: Poison, Slowness, Weakness, Wither, Spectral (Glowing), Levitation (Shulker), Instant Harming, and Healing rounds.
  - *(Future extras)*: Redstone Shock, Frost / Powder Snow, Warden Sonic, Flechette, Rubber/Training.
- [x] **IR Lasers & Night Vision / IR Optics**:
  - PEQ-15 IR laser invisible to the naked eye, brightly visible through the AN/PVS-14 IR Optic (`optic_ir_nvg`) or toggleable Night Vision Goggles (`[N]`).
- [x] **Tactical Armor & Plate Carriers**:
  - Wearable Tactical Plate Carrier (`strikeforce:bulletproof_vest`) in the chestplate slot with replaceable Ballistic Armor Plates (`strikeforce:armor_plate`), live durability + HUD plate bar, and caliber/AP-aware torso damage absorption.
- [x] **Survival Crafting**:
  - Configurable (`enable_survival_crafting`) crafting table recipes for Workbench, Ammo Box, Plate Carrier, Armor Plates, and all 5 throwables, plus Gunsmith Workbench offhand-reagent crafting for all special & Minecraft-native ammo types on any caliber.

---

## Phase 3 — Multiplayer Config Sync, `/strikeforce` OP Command & CS:GO Kill Feed *(Completed)*
- [x] **Server-to-Client Config Sync**:
  - Checksum handshake on `PlayerLoggedInEvent`; if a client's `settings.json` / `attachments.json` / `weapons.json` differs from the server, streams a compressed (`flate2`) snapshot over `strikeforce:config_sync`.
  - Session-only in-memory override on the client — never overwrites the player's local configs and restores them automatically on disconnect.
- [x] **`/strikeforce` OP Command** (requires permission level ≥ 2):
  - `/strikeforce config get <key>`
  - `/strikeforce config set <key> <value>` (saves to disk and broadcasts live to all connected players)
  - `/strikeforce config reload`
  - `/strikeforce ammo set <type>`
- [x] **CS:GO-Style Kill Feed & Tellraw JSON Formatting**:
  - Configurable Minecraft JSON text (`tellraw`-style) format strings with placeholders for killer, victim, weapon, and modifiers.
  - Per-modifier visibility toggles in `settings.json`: **Headshot**, **Wallbang**, **Through Smoke**, **While Flashed**, **No-Scope**, **Explosive**, **Blaze / Fire**, plus `kill_feed_show_mobs` toggle.
- [x] **Combat Feedback & Tuning**:
  - Configurable `global_headshot_multiplier`, `armor_penetration_scale`, suppression vignette (when enemy rounds snap near you), and incoming hit damage vignettes.

---

## Phase 4 — Multiplayer 3D Visuals, Spatial Audio & Blockbench-Native Pipeline
- [ ] **3rd-Person Weapon Rendering & F5 Camera Fix**:
  - Hide the 1st-person viewmodel cleanly when in F5 (`ThirdPersonBack` / `ThirdPersonFront`) and render real 3D held guns, attachments, muzzle flashes, and lasers on both the local player (in F5) and remote players in multiplayer.
- [ ] **Spatialized Multiplayer Gunshots & Supersonic Cracks**:
  - Distance-attenuated 3D gunfire audio for nearby players (with suppressor muffling) plus sharp supersonic crack/whiz sound effects when supersonic rounds pass near a player's head.
- [ ] **Blockbench-Native Weapon Format**:
  - First-class native Blockbench `.geo.json` + `.animation.json` / glTF loader driven purely by standard Blockbench **Locators** (`muzzle`, `ejection_port`, `iron_view`, `scope_mount`, `laser_diode`, `right_hand`, `left_hand`) so custom guns exported directly from Blockbench work immediately without coordinate hacks.
  - Isolate TaC Classic's legacy coordinate/animation translation cleanly inside a one-time importer module.

---

## Phase 5 — Tactical Polish & Extras
- [ ] **Weapon-Mounted Tactical Flashlight**:
  - Rail-mounted tactical flashlight attachment with dedicated ON/OFF toggle keybind, real dynamic light projection onto targeted blocks/entities in dark caves and at night, visible volumetric cone beam, and close-range glare effect in PvP.
- [ ] 45° offset / canted backup sights (pair a magnified scope with a canted red dot on the same rifle).
- [ ] Deployable bipods (recoil reduction when crouched or braced near a solid block).
- [ ] Shotgun chokes, trigger groups, and suppressor heat mirage.
- [ ] Loot table integration for survival exploration & SMP servers.
