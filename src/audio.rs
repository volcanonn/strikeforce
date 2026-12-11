//! Ultra-low-latency native `.ogg` audio engine for real TaC / TaCZ gunpack sounds.
//!
//! Lazily decodes Ogg/Vorbis sound files straight from the mounted `gunpacks/` ZIP/JAR
//! archives using `lewton`, caches stereo PCM buffers in memory, and mixes up to 24
//! simultaneous voices over a single Linux ALSA playback stream.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};

use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Direction, ValueOr};
use lewton::inside_ogg::OggStreamReader;

use crate::pack::GunpackRegistry;

const MAX_VOICES: usize = 24;

struct ActiveVoice {
    /// Interleaved stereo `f32` PCM resampled to device output sample rate.
    pcm: Arc<[f32]>,
    /// Current stereo frame index (fractional for pitch variation).
    frame_pos: f32,
    /// Frame step per output sample (`1.0` = normal pitch).
    frame_step: f32,
    gain: f32,
}

struct AudioHandle {
    sample_rate: u32,
    voices: Arc<Mutex<Vec<ActiveVoice>>>,
    cache: Mutex<HashMap<(u16, String), Option<Arc<[f32]>>>>,
    ding_pcm: Arc<[f32]>,
    hit_pcm: Arc<[f32]>,
    flash_pcm: Arc<[f32]>,
}

static AUDIO: OnceLock<Option<AudioHandle>> = OnceLock::new();

fn engine() -> Option<&'static AudioHandle> {
    AUDIO.get_or_init(init_audio).as_ref()
}

fn init_audio() -> Option<AudioHandle> {
    let voices: Arc<Mutex<Vec<ActiveVoice>>> = Arc::new(Mutex::new(Vec::with_capacity(MAX_VOICES)));
    let mix_voices = Arc::clone(&voices);
    let (tx, rx) = std::sync::mpsc::channel::<Option<u32>>();

    std::thread::Builder::new()
        .name("horizon-tacz-audio".into())
        .spawn(move || {
            let Ok(pcm) = PCM::new("default", Direction::Playback, false) else {
                let _ = tx.send(None);
                return;
            };
            let rate = {
                let Ok(hwp) = HwParams::any(&pcm) else {
                    let _ = tx.send(None);
                    return;
                };
                let _ = hwp.set_channels(2);
                let _ = hwp.set_rate(48_000, ValueOr::Nearest);
                let _ = hwp.set_format(Format::s16());
                let _ = hwp.set_access(Access::RWInterleaved);
                let _ = hwp.set_period_size(512, ValueOr::Nearest);
                let _ = hwp.set_buffer_size(2048);
                if pcm.hw_params(&hwp).is_err() {
                    let _ = tx.send(None);
                    return;
                }
                hwp.get_rate().unwrap_or(48_000).max(8_000)
            };
            let _ = pcm.prepare();
            let Ok(io) = pcm.io_i16() else {
                let _ = tx.send(None);
                return;
            };
            let _ = tx.send(Some(rate));
            let mut fbuf = [0.0f32; 512 * 2];
            let mut ibuf = [0i16; 512 * 2];
            loop {
                mix_into_f32(&mix_voices, &mut fbuf);
                for (dst, &src) in ibuf.iter_mut().zip(fbuf.iter()) {
                    *dst = (src.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
                if let Err(err) = io.writei(&ibuf) {
                    if pcm.try_recover(err, true).is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
            }
        })
        .ok()?;

    let sample_rate = rx.recv().ok()??;
    let ding_pcm = synthesize_headshot_ding(sample_rate);
    let hit_pcm = synthesize_body_hit_tick(sample_rate);
    let flash_pcm = synthesize_flashbang_tinnitus(sample_rate);
    Some(AudioHandle {
        sample_rate,
        voices,
        cache: Mutex::new(HashMap::new()),
        ding_pcm,
        hit_pcm,
        flash_pcm,
    })
}

fn mix_into_f32(voices: &Arc<Mutex<Vec<ActiveVoice>>>, out: &mut [f32]) {
    out.fill(0.0);
    let mut guard = voices.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_empty() {
        return;
    }

    let frames = out.len() / 2;
    for v in guard.iter_mut() {
        let total_frames = v.pcm.len() / 2;
        if total_frames < 2 {
            v.frame_pos = total_frames as f32;
            continue;
        }
        for f in 0..frames {
            let idx = v.frame_pos as usize;
            if idx + 1 >= total_frames {
                v.frame_pos = total_frames as f32;
                break;
            }
            let frac = v.frame_pos - idx as f32;
            let l0 = v.pcm[idx * 2];
            let r0 = v.pcm[idx * 2 + 1];
            let l1 = v.pcm[(idx + 1) * 2];
            let r1 = v.pcm[(idx + 1) * 2 + 1];
            let l = (l0 + (l1 - l0) * frac) * v.gain;
            let r = (r0 + (r1 - r0) * frac) * v.gain;

            let base = f * 2;
            out[base] += l;
            out[base + 1] += r;
            v.frame_pos += v.frame_step;
        }
    }
    guard.retain(|v| (v.frame_pos as usize) + 1 < v.pcm.len() / 2);

    // Smooth C1-continuous soft-knee limiter (zero step discontinuity at knee -> no crackling on loud shots!).
    for s in out.iter_mut() {
        let a = s.abs();
        if a > 0.78 {
            *s = s.signum() * (0.78 + 0.22 * ((a - 0.78) / 0.22).tanh());
        }
    }
}

/// Play a real `.ogg` gunpack sound (`sound_key`, e.g. `"tac:item.ak47_fire"`) through the
/// native audio engine. Returns `true` if a gunpack `.ogg` sound was found & played.
pub fn play_pack_sound(
    reg: &GunpackRegistry,
    pack_index: u16,
    sound_key: &str,
    volume: f32,
    pitch: f32,
) -> bool {
    let Some(eng) = engine() else {
        return false;
    };
    let cache_key = (pack_index, sound_key.to_string());
    // Fast-path cache hit under brief lock; decode `.ogg` OUTSIDE the mutex so concurrent playback never stalls!
    let cached_opt = {
        let cache = eng.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(&cache_key).cloned()
    };
    let pcm_opt: Option<Arc<[f32]>> = match cached_opt {
        Some(hit) => hit,
        None => {
            let decoded = reg
                .resolve_sound_entry(pack_index, sound_key)
                .and_then(|entry| reg.read_pack_entry(pack_index, &entry).ok())
                .and_then(|bytes| decode_ogg_stereo_resampled(&bytes, eng.sample_rate));
            let mut cache = eng.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(cache_key, decoded.clone());
            decoded
        }
    };

    let Some(pcm) = pcm_opt else {
        return false;
    };
    push_voice(eng, pcm, volume.clamp(0.05, 1.5), pitch.clamp(0.6, 1.6));
    true
}

/// Play a crisp tactile hitmarker sound (subtle tick for body hit, sharp metallic *ding* for headshot/kill).
pub fn play_hit_feedback(headshot: bool) {
    let Some(eng) = engine() else {
        return;
    };
    if headshot {
        push_voice(eng, Arc::clone(&eng.ding_pcm), 0.72, 1.0);
    } else {
        push_voice(eng, Arc::clone(&eng.hit_pcm), 0.55, 1.0);
    }
}

/// Play a CS:GO-style flashbang bang + high-pitched tinnitus ear ringing scaled by `intensity` (`0.0..=1.0`).
pub fn play_flashbang_tinnitus(intensity: f32) {
    let Some(eng) = engine() else {
        return;
    };
    let gain = (intensity.clamp(0.15, 1.0) * 0.85).min(0.95);
    push_voice(eng, Arc::clone(&eng.flash_pcm), gain, 1.0);
}

fn push_voice(eng: &AudioHandle, pcm: Arc<[f32]>, gain: f32, pitch: f32) {
    let mut guard = eng.voices.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_VOICES {
        guard.remove(0);
    }
    guard.push(ActiveVoice {
        pcm,
        frame_pos: 0.0,
        frame_step: pitch,
        gain,
    });
}

/// Decode an in-memory `.ogg` (Vorbis) file into stereo `f32` PCM resampled to `target_rate`.
fn decode_ogg_stereo_resampled(bytes: &[u8], target_rate: u32) -> Option<Arc<[f32]>> {
    let mut reader = OggStreamReader::new(Cursor::new(bytes)).ok()?;
    let ch = (reader.ident_hdr.audio_channels as usize).max(1);
    let src_rate = reader.ident_hdr.audio_sample_rate.max(8_000);

    let mut stereo_src: Vec<f32> = Vec::with_capacity(48_000);
    while let Ok(Some(pkt)) = reader.read_dec_packet_itl() {
        if ch == 1 {
            for s in pkt {
                let f = (s as f32) / 32768.0;
                stereo_src.push(f);
                stereo_src.push(f);
            }
        } else {
            for frame in pkt.chunks_exact(ch) {
                stereo_src.push((frame[0] as f32) / 32768.0);
                stereo_src.push((frame[1] as f32) / 32768.0);
            }
        }
    }

    if stereo_src.len() < 4 {
        return None;
    }
    if src_rate == target_rate {
        return Some(Arc::from(stereo_src));
    }

    // Linear resample to device output rate once at cache time.
    let src_frames = stereo_src.len() / 2;
    let ratio = src_rate as f64 / target_rate as f64;
    let dst_frames = ((src_frames as f64 / ratio).ceil() as usize).max(2);
    let mut resampled = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let pos = i as f64 * ratio;
        let idx = (pos as usize).min(src_frames - 2);
        let frac = (pos - idx as f64) as f32;
        let l = stereo_src[idx * 2] + (stereo_src[(idx + 1) * 2] - stereo_src[idx * 2]) * frac;
        let r =
            stereo_src[idx * 2 + 1] + (stereo_src[(idx + 1) * 2 + 1] - stereo_src[idx * 2 + 1]) * frac;
        resampled.push(l);
        resampled.push(r);
    }
    Some(Arc::from(resampled))
}

/// Crisp metallic headshot *DING!* (dual-harmonic bell ping, 160ms).
fn synthesize_headshot_ding(sample_rate: u32) -> Arc<[f32]> {
    let len = (sample_rate as f32 * 0.16) as usize;
    let mut pcm = Vec::with_capacity(len * 2);
    for i in 0..len {
        let t = i as f32 / sample_rate as f32;
        let env = (-t * 24.0).exp() * (t * 250.0).min(1.0);
        let s = ((t * 2280.0 * std::f32::consts::TAU).sin() * 0.55
            + (t * 3420.0 * std::f32::consts::TAU).sin() * 0.35
            + (t * 4560.0 * std::f32::consts::TAU).sin() * 0.15)
            * env
            * 0.55;
        pcm.push(s);
        pcm.push(s);
    }
    Arc::from(pcm)
}

/// Short crisp body hitmarker *thwip/tick* (45ms).
fn synthesize_body_hit_tick(sample_rate: u32) -> Arc<[f32]> {
    let len = (sample_rate as f32 * 0.045) as usize;
    let mut pcm = Vec::with_capacity(len * 2);
    for i in 0..len {
        let t = i as f32 / sample_rate as f32;
        let env = (-t * 85.0).exp();
        let s = (t * 1450.0 * std::f32::consts::TAU).sin() * env * 0.45;
        pcm.push(s);
        pcm.push(s);
    }
    Arc::from(pcm)
}

/// CS:GO-style flashbang: crisp concussive bang crack + high-pitched dual-sine tinnitus ear ringing (3.6 s).
fn synthesize_flashbang_tinnitus(sample_rate: u32) -> Arc<[f32]> {
    let dur = 3.6_f32;
    let len = (sample_rate as f32 * dur) as usize;
    let mut pcm = Vec::with_capacity(len * 2);
    let mut rng: u32 = 0xCAFE_BABE;
    for i in 0..len {
        let t = i as f32 / sample_rate as f32;
        // 1. Sharp concussive bang burst (first 140ms)
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let noise = ((rng as f32) / (u32::MAX as f32)) * 2.0 - 1.0;
        let bang_env = (-t * 28.0).exp();
        let punch = (t * 115.0 * std::f32::consts::TAU).sin() * (-t * 18.0).exp() * 0.65;
        let bang = (noise * 0.85 + punch) * bang_env;

        // 2. Classic high-pitched ear-ringing tinnitus (3820 Hz + 4090 Hz) fading smoothly over 3.5s
        let ring_attack = ((t - 0.02).max(0.0) * 16.0).min(1.0);
        let ring_decay = (1.0 - (t / dur)).max(0.0).powf(1.55);
        let ring = ((t * 3820.0 * std::f32::consts::TAU).sin() * 0.65
            + (t * 4090.0 * std::f32::consts::TAU).sin() * 0.35)
            * ring_attack
            * ring_decay
            * 0.32;

        let s = (bang + ring).clamp(-0.98, 0.98);
        pcm.push(s);
        pcm.push(s);
    }
    Arc::from(pcm)
}
