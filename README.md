# Minecraft: Strike Force

**Minecraft: Strike Force** (`strikeforce`) is a native Rust tactical combat mod for [Horizon](https://gitlab.com/horizon-rust/horizon) (Minecraft 26.3), featuring textured `wgpu` 3D first-person weapon rendering, physical ballistics with bullet drop and wall penetration, physical magazines with `+1` chamber mechanics, realistic weapon malfunctions, CS:GO-style throwables, and live 3D weapon customization.

> **Asset Policy:** This repository contains **zero third-party copyrighted models, textures, or sounds**. It ships as a clean-room Rust engine that loads **Blockbench-native** weapon packs or user-supplied **Timeless and Classics (TaC / TaCZ)** gunpacks locally on the user's machine.

---

## Features

- **Physical Ballistics & Penetration**: Server-simulated projectiles with velocity, gravity drop, air drag, distance falloff, multi-material penetration (glass shatter, foliage, wood, thin walls), shotgun pellet damage aggregation, and Target block Redstone bullseye scoring (`1–15`).
- **Tactical Magazine & Chamber Mechanics**:
  - Physical magazines (`strikeforce:magazine`) with real durability bars, independent `+1` chambered round (disabled realistically on open-bolt SMGs/LMGs, revolvers, break-action shotguns, and single-shot launchers), tube-fed shell-by-shell reloading, double-tap drop-mag speed reloads, and mag unloading.
  - Configurable loose ammo & throwable stack sizes (`16` bullets, `16` shotgun shells, `1` RPG rocket, `4` throwables) with server-enforced overflow policies (`truncate`, `keep`, `split_or_drop`).
- **Realistic Malfunctions & Handling**: Failure-to-feed, failure-to-extract, and stovepipe jams cleared via tap-rack (`[X]`), per-gun recoil profiles, weapon canting (`[` / `]`), optics-driven sniper scoping with a clean voxel-circle scope aperture, diegetic 3D holographic red dots, and wall-clipped 3D lasers.
- **3D Weapons, Throwables & Heavy Ordnance**:
  - Textured `wgpu` 3D viewmodels with glTF skeletal animations, world-space bouncing brass casings/shotgun shells, and 3D muzzle flash + rising smoke.
  - **RPG-7** firing a real 3D flying warhead with tail flame & smoke exhaust.
  - **CS:GO-style Throwables** with snowball-style throw animation & face-normal bounces: **M67 Frag**, **M84 Flashbang** (LOS-occluded whiteout + tinnitus), **M18 Smoke** (volumetric 3D smoke dome), **Decoy** (fake gunshots), and **Molotov Cocktail** (shatters on impact with fire pool & configurable trail delay).
  - **Ammo Box** & **Gunsmith Workbench** blocks.
- **100% Config-Driven (`config/strikeforce/`)**: Edit `settings.json`, `attachments.json`, and `weapons.json` freely without recompiling.

---

## Getting Weapon Models (TaC / TaCZ Gunpacks)

Because **Minecraft: Strike Force** does not bundle third-party assets, drop a compatible gunpack into your Horizon instance's `gunpacks/` folder before launching:

1. Download **Timeless and Classics Guns** (`tac-0.3.10.2-1.18.2.jar` on [Modrinth](https://modrinth.com/mod/timeless-and-classics-guns) or CurseForge) — or any **TaCZ** `.zip` gunpack.
2. Copy the downloaded `.jar` or `.zip` into your Horizon instance's `gunpacks/` directory (e.g. `~/.local/share/horizon/gunpacks/`).
3. Launch Horizon. On first boot, Strike Force automatically imports the models, textures, sounds, and animations and generates editable configs in `config/strikeforce/`:
   - `config/strikeforce/settings.json` — global stack sizes, ballistics, viewmodel, throwables, and Ammo Box tuning
   - `config/strikeforce/attachments.json` — optics, muzzles, grips, lasers, extended/drum mags, stocks, and gunskins
   - `config/strikeforce/weapons.json` — per-weapon stats, recoil, fire modes, sounds, and animation mappings

> Tip: Delete any file in `config/strikeforce/` to regenerate clean defaults on next launch.

---

## Building from Source (Horizon Native Mod)

Requires [Horizon Launcher](https://gitlab.com/horizon-rust/horizon) installed locally with the matching game build:

```bash
horizon-launcher native-build \
  --version nightly-2026-12-06-11cd443 \
  --trust-native-code \
  /path/to/strikeforce
```

---

## Default Controls

All keybinds are customizable in Minecraft's **Controls** menu under **Minecraft: Strike Force**:

| Action | Default Key |
|---|---|
| Fire Weapon | `Left Click` |
| Aim Down Sights (ADS) | `Right Click` |
| Reload (`x2` = Speed Drop-Mag) | `R` |
| Unload Magazine | `U` |
| Mag Check / Inspect | `C` |
| Clear Jam (Tap-Rack) | `X` |
| Switch Fire Mode | `V` |
| Weapon Attachments Menu | `Z` |
| Cant Weapon Left / Right | `[` / `]` |

---

## Roadmap

See [ROADMAP.md](./ROADMAP.md) for upcoming phases including per-bullet magazine types (Tracer, AP, HP, Subsonic, Blaze, Dragon's Breath, Tipped Potion rounds), Tactical Armor & Plate Carriers, Server→Client Config Sync, `/strikeforce` OP commands, CS:GO Kill Feed, 3rd-person weapon rendering, and native Blockbench locator support.

## License

MIT
