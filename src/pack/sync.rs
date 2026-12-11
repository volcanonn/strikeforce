//! Server-to-Client compressed configuration bundle (`settings.json` + `attachments.json` + `weapons.json`).
//!
//! - On login, the server sends a compact 8-byte hash (`strikeforce:config_hash`).
//! - If the client's local hash differs, it requests `strikeforce:config_req`.
//! - The server responds with a zlib-compressed `ConfigBundle` (`strikeforce:config_sync`), which the
//!   client applies strictly as a session-only in-memory override (never touching the user's local files!).
//! - On disconnect, the client automatically restores its local config baseline.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

#[derive(Clone, Debug, Default)]
pub struct ConfigBundle {
    pub settings_json: Vec<u8>,
    pub attachments_json: Vec<u8>,
    pub weapons_json: Vec<u8>,
}

impl ConfigBundle {
    /// Load the current `settings.json`, `attachments.json`, and `weapons.json` bytes from `cfg_dir`.
    pub fn load_from_dir(cfg_dir: &Path) -> Self {
        Self {
            settings_json: fs::read(cfg_dir.join("settings.json")).unwrap_or_default(),
            attachments_json: fs::read(cfg_dir.join("attachments.json")).unwrap_or_default(),
            weapons_json: fs::read(cfg_dir.join("weapons.json")).unwrap_or_default(),
        }
    }

    /// Deterministic 64-bit FNV-1a hash of the three configuration files.
    pub fn hash64(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for slice in [
            self.settings_json.as_slice(),
            self.attachments_json.as_slice(),
            self.weapons_json.as_slice(),
        ] {
            for &b in slice {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            h ^= 0xFF;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// Encode & zlib-compress the bundle into a compact byte payload for `strikeforce:config_sync`.
    pub fn encode_compressed(&self) -> Option<Vec<u8>> {
        let mut raw = Vec::with_capacity(
            12 + self.settings_json.len()
                + self.attachments_json.len()
                + self.weapons_json.len(),
        );
        raw.extend_from_slice(&(self.settings_json.len() as u32).to_le_bytes());
        raw.extend_from_slice(&self.settings_json);
        raw.extend_from_slice(&(self.attachments_json.len() as u32).to_le_bytes());
        raw.extend_from_slice(&self.attachments_json);
        raw.extend_from_slice(&(self.weapons_json.len() as u32).to_le_bytes());
        raw.extend_from_slice(&self.weapons_json);

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&raw).ok()?;
        enc.finish().ok()
    }

    /// Decompress & decode a `strikeforce:config_sync` payload (bounded to 4 MiB against zip bombs).
    pub fn decode_compressed(bytes: &[u8]) -> Option<Self> {
        let mut dec = ZlibDecoder::new(bytes).take(4 * 1024 * 1024);
        let mut raw = Vec::new();
        dec.read_to_end(&mut raw).ok()?;
        let mut off = 0usize;
        let read_blob = |off: &mut usize| -> Option<Vec<u8>> {
            let len = u32::from_le_bytes(raw.get(*off..*off + 4)?.try_into().ok()?) as usize;
            *off += 4;
            let slice = raw.get(*off..*off + len)?;
            *off += len;
            Some(slice.to_vec())
        };
        let settings_json = read_blob(&mut off)?;
        let attachments_json = read_blob(&mut off)?;
        let weapons_json = read_blob(&mut off)?;
        Some(Self {
            settings_json,
            attachments_json,
            weapons_json,
        })
    }
}
