//! Unified, high-performance gunpack registry & archive loader.
//!
//! Design goals for runtime performance:
//! 1. **Fast startup:** Scans `.zip`/`.jar` central directories once, parses lightweight
//!    weapon JSON stats, and records entry indices without decompressing heavy PNGs/OGGs
//!    or 3D models until a weapon is actually equipped.
//! 2. **O(1) hot-path lookups:** Weapons are stored in a contiguous `Box<[GunDef]>` indexed
//!    by dense `GunId(u32)`.
//! 3. **Lazy caching:** Models and animations are decoded once on demand and cached in memory.
//! 4. **Zero network access:** Reads strictly from local files dropped into `gunpacks/`.

pub mod bedrock;
pub mod config;
pub mod json;
pub mod model;
pub mod sync;
pub mod tac_classic;
pub mod tacz;
pub mod weapon;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use zip::ZipArchive;

use self::model::{AnimationClip, ModelGeometry};
use self::weapon::{AttachmentDef, GunDef, GunId, ModSettings, PackFormat};

/// Metadata for one mounted gunpack archive (`.zip` or `.jar`).
/// Keeps the `ZipArchive<File>` open behind a `Mutex` so lazy asset reads
/// never re-parse the central directory (eliminating lag spikes on gun cycling).
pub struct LoadedPack {
    pub name: String,
    pub path: PathBuf,
    pub format: PackFormat,
    pub gun_count: usize,
    /// Map of archive entry path -> zip entry index for O(1) lazy extraction.
    entry_index: HashMap<String, usize>,
    /// Parsed `sounds.json` event -> sound resource path (e.g. `"item.ak47_fire"` -> `"tac:item/ak47_fire"`).
    sound_map: HashMap<String, String>,
    /// Open archive handle for fast O(1) entry decompression.
    archive: Mutex<ZipArchive<File>>,
}

/// Summary returned after scanning a gunpacks directory.
#[derive(Clone, Debug, Default)]
pub struct LoadReport {
    pub packs_loaded: usize,
    pub guns_loaded: usize,
    pub warnings: Vec<String>,
}

/// Thread-safe, read-mostly registry of all loaded gunpacks and zero-copy `Arc` asset caches.
pub struct GunpackRegistry {
    pub packs: Box<[Arc<LoadedPack>]>,
    pub guns: Box<[GunDef]>,
    pub attachments: HashMap<String, AttachmentDef>,
    pub attachment_order: Box<[String]>,
    pub settings: ModSettings,
    gun_by_key: HashMap<String, GunId>,
    model_cache: Arc<RwLock<HashMap<(u16, String), Arc<ModelGeometry>>>>,
    anim_cache: Arc<RwLock<HashMap<(u16, String), Arc<[AnimationClip]>>>>,
    optic_z_center_cache: Arc<RwLock<HashMap<(u16, String, i32), f32>>>,
}

impl Default for GunpackRegistry {
    fn default() -> Self {
        Self::empty()
    }
}

impl GunpackRegistry {
    pub fn empty() -> Self {
        Self {
            packs: Box::new([]),
            guns: Box::new([]),
            attachments: HashMap::new(),
            attachment_order: Box::new([]),
            settings: ModSettings::default(),
            gun_by_key: HashMap::new(),
            model_cache: Arc::new(RwLock::new(HashMap::new())),
            anim_cache: Arc::new(RwLock::new(HashMap::new())),
            optic_z_center_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Build a fast session override sharing open pack archives & decoded model/animation caches
    /// with updated `ModSettings` (used by `/strikeforce config set`).
    pub fn with_settings(&self, settings: ModSettings) -> Self {
        Self {
            packs: self.packs.clone(),
            guns: self.guns.clone(),
            attachments: self.attachments.clone(),
            attachment_order: self.attachment_order.clone(),
            settings,
            gun_by_key: self.gun_by_key.clone(),
            model_cache: Arc::clone(&self.model_cache),
            anim_cache: Arc::clone(&self.anim_cache),
            optic_z_center_cache: Arc::clone(&self.optic_z_center_cache),
        }
    }

    /// Build a fast session override sharing open pack archives & decoded caches with a synced
    /// `ConfigBundle` (`settings.json`, `attachments.json`, `weapons.json`) — never touches disk!
    pub fn with_config_bundle(&self, bundle: &sync::ConfigBundle) -> Self {
        let settings = if !bundle.settings_json.is_empty() {
            config::parse_settings_bytes(&bundle.settings_json).unwrap_or_else(|| self.settings.clone())
        } else {
            self.settings.clone()
        };
        let (attachments, attachment_order) = if !bundle.attachments_json.is_empty() {
            let (m, ord) = config::parse_attachments_bytes(&bundle.attachments_json);
            if !m.is_empty() {
                (m, ord)
            } else {
                (self.attachments.clone(), self.attachment_order.clone())
            }
        } else {
            (self.attachments.clone(), self.attachment_order.clone())
        };
        let mut guns = self.guns.to_vec();
        if !bundle.weapons_json.is_empty() {
            config::apply_weapons_bytes(&bundle.weapons_json, &mut guns);
        }
        Self {
            packs: self.packs.clone(),
            guns: guns.into_boxed_slice(),
            attachments,
            attachment_order,
            settings,
            gun_by_key: self.gun_by_key.clone(),
            model_cache: Arc::clone(&self.model_cache),
            anim_cache: Arc::clone(&self.anim_cache),
            optic_z_center_cache: Arc::clone(&self.optic_z_center_cache),
        }
    }

    /// Scan all `.zip` and `.jar` files in `dir` and build a unified `GunpackRegistry`.
    pub fn load_directory(dir: &Path) -> (Self, LoadReport) {
        let mut report = LoadReport::default();
        let mut packs = Vec::new();
        let mut guns = Vec::new();
        let mut gun_by_key = HashMap::new();

        let Ok(entries) = fs::read_dir(dir) else {
            return (Self::empty(), report);
        };

        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("jar"))
            })
            .collect();
        paths.sort();

        for path in paths {
            match load_archive(&path, packs.len() as u16, &mut guns, &mut gun_by_key, &mut report) {
                Ok(Some(pack)) => {
                    report.packs_loaded += 1;
                    packs.push(pack);
                }
                Ok(None) => {}
                Err(err) => {
                    report
                        .warnings
                        .push(format!("{}: {err}", path.display()));
                }
            }
        }

        // Load `config/strikeforce/attachments.json` first, then apply/normalize `weapons.json`
        // (resolving sound paths and per-gun `allowed_attachments` once).
        let cfg_dir = dir
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("config")
            .join("strikeforce");
        let settings = config::load_or_create_settings(&cfg_dir.join("settings.json"));
        let (attachments, attachment_order) =
            config::load_or_create_attachments_config(&cfg_dir.join("attachments.json"));
        config::sync_and_apply_weapons_config(
            &cfg_dir.join("weapons.json"),
            &mut guns,
            &attachments,
            &attachment_order,
            |pack_idx, sound_key| {
                packs
                    .get(pack_idx as usize)
                    .and_then(|p| resolve_sound_in_pack(p, sound_key))
            },
        );

        report.guns_loaded = guns.len();

        let registry = Self {
            packs: packs.into_iter().map(Arc::new).collect::<Vec<_>>().into_boxed_slice(),
            guns: guns.into_boxed_slice(),
            attachments,
            attachment_order,
            settings,
            gun_by_key,
            model_cache: Arc::new(RwLock::new(HashMap::new())),
            anim_cache: Arc::new(RwLock::new(HashMap::new())),
            optic_z_center_cache: Arc::new(RwLock::new(HashMap::new())),
        };

        (registry, report)
    }

    /// O(1) direct index lookup by dense `GunId`.
    #[inline]
    pub fn gun(&self, id: GunId) -> Option<&GunDef> {
        self.guns.get(id.0 as usize)
    }

    /// Lookup a gun's dense `GunId` by its namespaced key (e.g. `"tac:ak47"` or `"tacz:ak47"`).
    #[inline]
    pub fn find_gun_id(&self, key: &str) -> Option<GunId> {
        self.gun_by_key.get(key).copied()
    }

    /// Lazily load and cache the primary 3D `ModelGeometry` for `gun_id` (zero-copy `Arc` cache hit!).
    pub fn load_gun_model(&self, gun_id: GunId) -> Result<Arc<ModelGeometry>, String> {
        let gun = self
            .gun(gun_id)
            .ok_or_else(|| format!("unknown gun id {}", gun_id.0))?;
        let model_path = gun
            .assets
            .model
            .as_deref()
            .ok_or_else(|| format!("gun {} has no model path", gun.key))?;

        let cache_key = (gun.pack_index, model_path.to_string());
        if let Ok(guard) = self.model_cache.read()
            && let Some(cached) = guard.get(&cache_key)
        {
            return Ok(Arc::clone(cached));
        }

        let bytes = self.read_pack_entry(gun.pack_index, model_path)?;
        let geom = Arc::new(match gun.format {
            PackFormat::TaCZ => {
                bedrock::parse_bedrock_geometry(&bytes, gun.assets.texture.as_deref())?
            }
            PackFormat::TaCClassic => tac_classic::parse_mc_item_model(&gun.key, &bytes)?,
        });

        if let Ok(mut guard) = self.model_cache.write() {
            guard.insert(cache_key, Arc::clone(&geom));
        }
        Ok(geom)
    }

    /// Lazily load and cache any standalone Minecraft JSON model (e.g., 3D mounted optics/scopes/grenades)
    /// from a pack archive with zero-copy `Arc` cache hits!
    pub fn load_standalone_model(
        &self,
        pack_index: u16,
        entry_path: &str,
    ) -> Option<Arc<ModelGeometry>> {
        let cache_key = (pack_index, entry_path.to_string());
        if let Ok(guard) = self.model_cache.read()
            && let Some(cached) = guard.get(&cache_key)
        {
            return Some(Arc::clone(cached));
        }
        let bytes = self.read_pack_entry(pack_index, entry_path).ok()?;
        let geom = Arc::new(tac_classic::parse_mc_item_model(entry_path, &bytes).ok()?);
        if let Ok(mut guard) = self.model_cache.write() {
            guard.insert(cache_key, Arc::clone(&geom));
        }
        Some(geom)
    }

    /// Compute and cache the rotated Z-midpoint (in Blockbench texels) of a standalone optic model once!
    pub fn optic_rotated_z_center(
        &self,
        pack_index: u16,
        entry_path: &str,
        rot_y_deg: f32,
        geo: &ModelGeometry,
    ) -> f32 {
        let key = (pack_index, entry_path.to_string(), (rot_y_deg * 10.0).round() as i32);
        if let Ok(guard) = self.optic_z_center_cache.read()
            && let Some(&cz) = guard.get(&key)
        {
            return cz;
        }
        let rot_mat = glam::Mat4::from_rotation_y(rot_y_deg.to_radians());
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for c in geo.cuboids.iter() {
            for &x in &[c.from.x, c.to.x] {
                for &y in &[c.from.y, c.to.y] {
                    for &z in &[c.from.z, c.to.z] {
                        let r = rot_mat
                            .transform_point3(glam::Vec3::new(x - 8.0, y - 8.0, z - 8.0))
                            + glam::Vec3::splat(8.0);
                        min_z = min_z.min(r.z);
                        max_z = max_z.max(r.z);
                    }
                }
            }
        }
        let cz = if min_z.is_finite() {
            (min_z + max_z) * 0.5
        } else {
            8.0
        };
        if let Ok(mut guard) = self.optic_z_center_cache.write() {
            guard.insert(key, cz);
        }
        cz
    }

    /// Lazily load and cache animation clips for a specific animation entry on `gun_id` (`Arc` cache hit!).
    pub fn load_gun_animation(
        &self,
        gun_id: GunId,
        anim_key: &str,
    ) -> Result<Arc<[AnimationClip]>, String> {
        let gun = self
            .gun(gun_id)
            .ok_or_else(|| format!("unknown gun id {}", gun_id.0))?;
        let (_, anim_path) = gun
            .assets
            .animations
            .iter()
            .find(|(k, _)| k == anim_key)
            .or_else(|| gun.assets.animations.iter().find(|(k, _)| k == "all"))
            .ok_or_else(|| format!("gun {} has no animation '{anim_key}'", gun.key))?;

        let cache_key = (gun.pack_index, anim_path.clone());
        if let Ok(guard) = self.anim_cache.read()
            && let Some(cached) = guard.get(&cache_key)
        {
            return Ok(Arc::clone(cached));
        }

        let bytes = self.read_pack_entry(gun.pack_index, anim_path)?;
        let clips: Arc<[AnimationClip]> = Arc::from(match gun.format {
            PackFormat::TaCZ => bedrock::parse_bedrock_animations(&bytes)?,
            PackFormat::TaCClassic => {
                vec![tac_classic::parse_gltf_animation(anim_key, &bytes)?]
            }
        });

        if let Ok(mut guard) = self.anim_cache.write() {
            guard.insert(cache_key, Arc::clone(&clips));
        }
        Ok(clips)
    }

    /// Read raw asset bytes (e.g. `.png` texture or `.ogg` sound) from a pack archive on demand.
    /// Uses the cached open `ZipArchive` handle for zero central-directory re-parsing overhead.
    pub fn read_pack_entry(&self, pack_index: u16, entry_path: &str) -> Result<Vec<u8>, String> {
        let pack = self
            .packs
            .get(pack_index as usize)
            .ok_or_else(|| format!("invalid pack index {pack_index}"))?;
        let &zip_idx = pack
            .entry_index
            .get(entry_path)
            .ok_or_else(|| format!("entry not found in {}: {entry_path}", pack.name))?;
        let mut archive = pack
            .archive
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut entry = archive
            .by_index(zip_idx)
            .map_err(|e| format!("zip read error on {entry_path}: {e}"))?;
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("io error reading {entry_path}: {e}"))?;
        Ok(buf)
    }

    /// Resolve a Minecraft/TaC texture reference like `"tac:items/ak47_uv"` or `"tacz:gun/uv/m4a1"`
    /// to an archive entry path inside `pack_index`.
    pub fn resolve_texture_entry(&self, pack_index: u16, tex_ref: &str) -> Option<String> {
        let pack = self.packs.get(pack_index as usize)?;
        if pack.entry_index.contains_key(tex_ref) {
            return Some(tex_ref.to_string());
        }
        let (ns, path) = match tex_ref.split_once(':') {
            Some((n, p)) => (n, p),
            None => ("tac", tex_ref),
        };
        let clean = path.strip_suffix(".png").unwrap_or(path);
        let candidates = [
            format!("assets/{ns}/textures/{clean}.png"),
            format!("assets/{ns}/textures/item/{clean}.png"),
            format!("assets/{ns}/textures/items/{clean}.png"),
            format!("assets/tacz/custom/tacz_default_gun/assets/{ns}/textures/{clean}.png"),
        ];
        for c in candidates {
            if pack.entry_index.contains_key(&c) {
                return Some(c);
            }
        }
        None
    }

    /// Resolve a normalized `.ogg` entry path (O(1) direct hit from `weapons.json`)
    /// or fall back to `sounds.json` mapping if a custom override uses a logical sound key.
    pub fn resolve_sound_entry(&self, pack_index: u16, sound_key: &str) -> Option<String> {
        let pack = self.packs.get(pack_index as usize)?;
        resolve_sound_in_pack(pack, sound_key)
    }

    /// Resolve raw PNG bytes for an ammo caliber's hotbar/inventory icon directly from loaded gunpacks
    /// (reads `assets/<ns>/models/item/<short>.json -> textures.layer0` or TaCZ `ammo/slot/*.png`).
    pub fn resolve_ammo_texture_bytes(&self, ammo_key: &str) -> Option<Vec<u8>> {
        let (ns, short) = match ammo_key.split_once(':') {
            Some((n, s)) => (n, s),
            None => ("tac", ammo_key),
        };
        for (pack_idx, pack) in self.packs.iter().enumerate() {
            let pidx = pack_idx as u16;
            // 1. Check item model JSON `textures.layer0` (covers all TaC Classic `hotbar_icons/b_*.png`!)
            let model_entry = format!("assets/{ns}/models/item/{short}.json");
            if pack.entry_index.contains_key(&model_entry)
                && let Ok(bytes) = self.read_pack_entry(pidx, &model_entry)
                && let Ok(val) = json::from_slice(&bytes)
                && let Some(layer0) = val
                    .get("textures")
                    .and_then(|t| t.get("layer0"))
                    .and_then(json::Value::as_str)
                && let Some(tex_entry) = self.resolve_texture_entry(pidx, layer0)
                && let Ok(png) = self.read_pack_entry(pidx, &tex_entry)
            {
                return Some(png);
            }
            // 2. Direct fallback paths (TaCZ slot icons & TaC item textures)
            let direct = [
                format!("assets/{ns}/textures/ammo/slot/{short}.png"),
                format!("assets/tacz/custom/tacz_default_gun/assets/{ns}/textures/ammo/slot/{short}.png"),
                format!("assets/{ns}/textures/items/{short}.png"),
                format!("assets/{ns}/textures/item/{short}.png"),
            ];
            for cand in direct {
                if pack.entry_index.contains_key(&cand)
                    && let Ok(png) = self.read_pack_entry(pidx, &cand)
                {
                    return Some(png);
                }
            }
        }
        None
    }
}

fn load_archive(
    path: &Path,
    pack_index: u16,
    guns: &mut Vec<GunDef>,
    gun_by_key: &mut HashMap<String, GunId>,
    report: &mut LoadReport,
) -> Result<Option<LoadedPack>, String> {
    let file = File::open(path).map_err(|e| format!("open failed: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("invalid zip/jar: {e}"))?;

    // Single pass over zip central directory to build O(1) entry index (no decompression yet).
    let len = archive.len();
    let mut entry_index = HashMap::with_capacity(len);
    let mut tacz_prefixes: Vec<String> = Vec::new();
    let mut has_tac_classic = false;

    for i in 0..len {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        let name = entry.name().to_string();
        if name.starts_with("data/tac/guns/") && name.ends_with(".json") {
            has_tac_classic = true;
        }
        // Detect TaCZ root pack (`data/<ns>/index/guns/*.json`) or embedded default pack
        // inside a TaCZ `.jar` (`assets/tacz/custom/<pack>/data/<ns>/index/guns/*.json`).
        if let Some(pos) = name.find("data/") {
            let rest = &name[pos + 5..];
            if rest.contains("/index/guns/") && rest.ends_with(".json") {
                let prefix = name[..pos].to_string();
                if !tacz_prefixes.contains(&prefix) {
                    tacz_prefixes.push(prefix);
                }
            }
        }
        entry_index.insert(name, i);
    }

    let start_guns = guns.len();
    let pack_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    let sound_map = parse_pack_sounds_json(&mut archive, &entry_index);

    if !tacz_prefixes.is_empty() {
        for prefix in &tacz_prefixes {
            load_tacz_from_archive(
                &mut archive,
                &entry_index,
                prefix,
                pack_index,
                guns,
                gun_by_key,
                report,
            );
        }
        return Ok(Some(LoadedPack {
            name: pack_name,
            path: path.to_path_buf(),
            format: PackFormat::TaCZ,
            gun_count: guns.len() - start_guns,
            entry_index,
            sound_map,
            archive: Mutex::new(archive),
        }));
    }

    if has_tac_classic {
        load_tac_classic_from_archive(
            &mut archive,
            &entry_index,
            pack_index,
            guns,
            gun_by_key,
            report,
        );
        return Ok(Some(LoadedPack {
            name: pack_name,
            path: path.to_path_buf(),
            format: PackFormat::TaCClassic,
            gun_count: guns.len() - start_guns,
            entry_index,
            sound_map,
            archive: Mutex::new(archive),
        }));
    }

    Ok(None)
}

fn load_tacz_from_archive(
    archive: &mut ZipArchive<File>,
    entry_index: &HashMap<String, usize>,
    root_prefix: &str,
    pack_index: u16,
    guns: &mut Vec<GunDef>,
    gun_by_key: &mut HashMap<String, GunId>,
    report: &mut LoadReport,
) {
    let data_prefix = format!("{root_prefix}data/");
    let mut index_entries: Vec<(String, String, usize)> = entry_index
        .iter()
        .filter_map(|(name, &idx)| {
            let rest = name.strip_prefix(&data_prefix)?;
            let (ns, after_ns) = rest.split_once("/index/guns/")?;
            let gun_id = after_ns.strip_suffix(".json")?;
            if gun_id.contains('/') {
                return None;
            }
            Some((ns.to_string(), gun_id.to_string(), idx))
        })
        .collect();
    index_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    for (ns, gun_id, zip_idx) in index_entries {
        let Ok(idx_bytes) = read_zip_idx(archive, zip_idx) else {
            continue;
        };
        let parsed_idx = match tacz::parse_sf_gun_index(&ns, &gun_id, &idx_bytes) {
            Ok(i) => i,
            Err(e) => {
                report.warnings.push(e);
                continue;
            }
        };

        let (dns, dpath) = tacz::split_ns(&parsed_idx.data_ref, &ns);
        let data_entry = format!("{root_prefix}data/{dns}/data/guns/{dpath}.json");
        let Some(&data_zip_idx) = entry_index.get(&data_entry) else {
            report
                .warnings
                .push(format!("missing tacz gun data: {data_entry}"));
            continue;
        };
        let Ok(data_bytes) = read_zip_idx(archive, data_zip_idx) else {
            continue;
        };

        let (disp_ns, disp_path) = tacz::split_ns(&parsed_idx.display_ref, &ns);
        let disp_entry = format!("{root_prefix}assets/{disp_ns}/display/guns/{disp_path}.json");
        let disp_bytes = entry_index
            .get(&disp_entry)
            .and_then(|&i| read_zip_idx(archive, i).ok());

        let id = GunId(guns.len() as u32);
        match tacz::parse_sf_gun(
            &parsed_idx,
            &data_bytes,
            disp_bytes.as_deref(),
            root_prefix,
            id,
            pack_index,
            entry_index,
        ) {
            Ok(gun) => {
                gun_by_key.insert(gun.key.clone(), id);
                guns.push(gun);
            }
            Err(e) => report.warnings.push(e),
        }
    }
}

fn load_tac_classic_from_archive(
    archive: &mut ZipArchive<File>,
    entry_index: &HashMap<String, usize>,
    pack_index: u16,
    guns: &mut Vec<GunDef>,
    gun_by_key: &mut HashMap<String, GunId>,
    report: &mut LoadReport,
) {
    let mut gun_entries: Vec<(String, usize)> = entry_index
        .iter()
        .filter_map(|(name, &idx)| {
            let gun_name = name.strip_prefix("data/tac/guns/")?.strip_suffix(".json")?;
            if gun_name.contains('/') {
                return None;
            }
            Some((gun_name.to_string(), idx))
        })
        .collect();
    gun_entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (gun_name, zip_idx) in gun_entries {
        let Ok(bytes) = read_zip_idx(archive, zip_idx) else {
            continue;
        };
        let item_path = format!("assets/tac/models/item/{gun_name}.json");
        let item_bytes = entry_index
            .get(&item_path)
            .and_then(|&idx| read_zip_idx(archive, idx).ok());
        let id = GunId(guns.len() as u32);
        match tac_classic::parse_tac_gun_json(
            &gun_name,
            &bytes,
            item_bytes.as_deref(),
            id,
            pack_index,
            entry_index,
        ) {
            Ok(gun) => {
                // Skip unfinished WIP stub JSONs that have no 3D model file in the archive.
                if gun.assets.model.is_none() {
                    continue;
                }
                gun_by_key.insert(gun.key.clone(), id);
                guns.push(gun);
            }
            Err(e) => report.warnings.push(e),
        }
    }
}

fn resolve_sound_in_pack(pack: &LoadedPack, sound_key: &str) -> Option<String> {
    if pack.entry_index.contains_key(sound_key) {
        return Some(sound_key.to_string());
    }
    let (ns, raw_path) = match sound_key.split_once(':') {
        Some((n, p)) => (n, p),
        None => ("tac", sound_key),
    };
    let mapped = pack
        .sound_map
        .get(raw_path)
        .or_else(|| pack.sound_map.get(sound_key))
        .map(String::as_str)
        .unwrap_or(sound_key);
    let (m_ns, m_path) = match mapped.split_once(':') {
        Some((n, p)) => (n, p),
        None => (ns, mapped),
    };
    let clean = m_path.strip_suffix(".ogg").unwrap_or(m_path);
    let dot_to_slash = clean.replace('.', "/");
    let candidates = [
        format!("assets/{m_ns}/sounds/{clean}.ogg"),
        format!("assets/{m_ns}/sounds/{dot_to_slash}.ogg"),
        format!("assets/tacz/custom/tacz_default_gun/assets/{m_ns}/sounds/{clean}.ogg"),
    ];
    for c in candidates {
        if pack.entry_index.contains_key(&c) {
            return Some(c);
        }
    }
    None
}

fn parse_pack_sounds_json(
    archive: &mut ZipArchive<File>,
    entry_index: &HashMap<String, usize>,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let sound_files: Vec<usize> = entry_index
        .iter()
        .filter_map(|(name, &idx)| {
            if name.ends_with("/sounds.json") {
                Some(idx)
            } else {
                None
            }
        })
        .collect();
    for idx in sound_files {
        let Ok(bytes) = read_zip_idx(archive, idx) else {
            continue;
        };
        let Ok(root) = json::from_slice(&bytes) else {
            continue;
        };
        let Some(obj) = root.as_object() else {
            continue;
        };
        for (event_key, entry) in obj {
            let first = entry
                .get("sounds")
                .and_then(json::Value::as_array)
                .and_then(|arr| arr.first());
            let sound_name = first.and_then(|item| {
                item.as_str()
                    .or_else(|| item.get("name").and_then(json::Value::as_str))
            });
            if let Some(s) = sound_name {
                map.insert(event_key.clone(), s.to_string());
            }
        }
    }
    map
}

fn read_zip_idx(archive: &mut ZipArchive<File>, idx: usize) -> Result<Vec<u8>, String> {
    let mut entry = archive.by_index(idx).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}
