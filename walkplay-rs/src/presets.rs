//! Preset storage and AutoEQ / Equalizer APO text import-export.

use crate::protocol::{default_bands, Band, FilterType, NUM_BANDS, OFFSET_MAX, OFFSET_MIN};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub bands: Vec<Band>,
    /// DAC EQ volume / pre-gain in dB.
    pub offset: i32,
}

impl Preset {
    pub fn flat(name: &str) -> Self {
        Preset {
            name: name.into(),
            bands: default_bands(),
            offset: 0,
        }
    }
}

fn mk(name: &str, offset: i32, bands: &[(FilterType, f64, f64, f64)]) -> Preset {
    Preset {
        name: name.into(),
        offset,
        bands: bands
            .iter()
            .map(|&(k, f, q, g)| Band::new(k, f, q, g))
            .collect(),
    }
}

pub fn builtin() -> Vec<Preset> {
    use FilterType::*;
    vec![
        Preset::flat("Flat (PURE)"),
        mk(
            "Bass boost",
            -5,
            &[
                (LowShelf, 105.0, 0.7, 5.0),
                (Peak, 200.0, 0.75, 0.0),
                (Peak, 500.0, 0.75, 0.0),
                (Peak, 1000.0, 0.75, 0.0),
                (Peak, 2500.0, 0.75, 0.0),
                (Peak, 5000.0, 0.75, 0.0),
                (Peak, 10000.0, 0.75, 0.0),
                (Peak, 15000.0, 0.75, 0.0),
            ],
        ),
        mk(
            "Vocal",
            -3,
            &[
                (Peak, 50.0, 0.75, -1.0),
                (Peak, 200.0, 0.75, -1.5),
                (Peak, 500.0, 0.75, 0.5),
                (Peak, 1000.0, 0.9, 2.0),
                (Peak, 2500.0, 1.0, 3.0),
                (Peak, 5000.0, 0.75, 1.0),
                (Peak, 10000.0, 0.75, 0.0),
                (Peak, 15000.0, 0.75, -0.5),
            ],
        ),
        mk(
            "V-shape",
            -5,
            &[
                (LowShelf, 90.0, 0.7, 4.5),
                (Peak, 200.0, 0.75, 1.0),
                (Peak, 500.0, 0.75, -1.5),
                (Peak, 1000.0, 0.75, -2.0),
                (Peak, 2500.0, 0.75, -0.5),
                (Peak, 5000.0, 0.75, 1.5),
                (HighShelf, 10000.0, 0.7, 4.0),
                (Peak, 15000.0, 0.75, 0.0),
            ],
        ),
        mk(
            "Treble soften",
            0,
            &[
                (Peak, 50.0, 0.75, 0.0),
                (Peak, 200.0, 0.75, 0.0),
                (Peak, 500.0, 0.75, 0.0),
                (Peak, 1000.0, 0.75, 0.0),
                (Peak, 2500.0, 0.75, 0.0),
                (Peak, 6000.0, 2.0, -3.0),
                (HighShelf, 9000.0, 0.7, -3.0),
                (Peak, 15000.0, 0.75, 0.0),
            ],
        ),
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub current: Preset,
    pub user_presets: Vec<Preset>,
    pub live_preview: bool,
    pub show_all_devices: bool,
    pub last_device: Option<(u16, u16)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            current: Preset::flat("Custom"),
            user_presets: vec![],
            live_preview: true,
            show_all_devices: false,
            last_device: None,
        }
    }
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("WalkPlayEQ").join("settings.json")
}

pub fn load_settings() -> Settings {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
        .map(|mut s| {
            normalise(&mut s.current);
            s.user_presets.iter_mut().for_each(normalise);
            s
        })
        .unwrap_or_default()
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    let p = config_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&p, json).map_err(|e| e.to_string())
}

/// Ensure exactly NUM_BANDS bands with clamped values.
pub fn normalise(p: &mut Preset) {
    let defaults = default_bands();
    p.bands.truncate(NUM_BANDS);
    while p.bands.len() < NUM_BANDS {
        let mut b = defaults[p.bands.len()];
        b.enabled = false;
        p.bands.push(b);
    }
    for b in &mut p.bands {
        let en = b.enabled;
        *b = b.clamped();
        b.enabled = en;
    }
    p.offset = p.offset.clamp(OFFSET_MIN, OFFSET_MAX);
}

pub struct Imported {
    pub preset: Preset,
    pub warnings: Vec<String>,
}

/// Parse AutoEQ "ParametricEQ.txt" / Equalizer APO filter text.
pub fn import_text(name: &str, text: &str) -> Result<Imported, String> {
    let mut bands = Vec::new();
    let mut preamp = 0.0f64;
    let mut warnings = Vec::new();
    let mut extra = 0;
    for raw in text.lines() {
        let line = raw.trim();
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("preamp:") {
            preamp = number_after(&lower, "preamp:").unwrap_or(0.0);
            continue;
        }
        if !lower.starts_with("filter") {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        let up: Vec<String> = toks.iter().map(|t| t.to_ascii_uppercase()).collect();
        if up.iter().any(|t| t == "OFF") {
            continue;
        }
        let kind = up.iter().find_map(|t| match t.as_str() {
            "PK" | "PEQ" | "MODAL" => Some(FilterType::Peak),
            "LS" | "LSC" | "LSQ" => Some(FilterType::LowShelf),
            "HS" | "HSC" | "HSQ" => Some(FilterType::HighShelf),
            "LP" | "LPQ" => Some(FilterType::LowPass),
            "HP" | "HPQ" => Some(FilterType::HighPass),
            _ => None,
        });
        let Some(kind) = kind else {
            warnings.push(format!("Skipped unsupported filter: {line}"));
            continue;
        };
        let val = |key: &str| -> Option<f64> {
            let i = up.iter().position(|t| t == key)?;
            toks.get(i + 1)?.replace(',', ".").parse().ok()
        };
        let Some(freq) = val("FC") else {
            warnings.push(format!("No frequency in: {line}"));
            continue;
        };
        let q = val("Q").unwrap_or(0.707);
        let gain = val("GAIN").unwrap_or(0.0);
        if bands.len() >= NUM_BANDS {
            extra += 1;
            continue;
        }
        let b = Band::new(kind, freq, q, gain);
        let c = b.clamped();
        if (c.gain - gain).abs() > 1e-9 || (c.q - q).abs() > 1e-9 || (c.freq - freq).abs() > 0.5 {
            warnings.push(format!(
                "Band {} clamped to device limits (±10 dB, Q 0.1–10, 20 Hz–20 kHz)",
                bands.len() + 1
            ));
        }
        bands.push(c);
    }
    if bands.is_empty() {
        return Err("No filters found. Expected lines like \"Filter 1: ON PK Fc 105 Hz Gain -2.3 dB Q 0.70\".".into());
    }
    if extra > 0 {
        warnings.push(format!(
            "The device has {NUM_BANDS} bands; {extra} extra filter(s) were dropped."
        ));
    }
    let offset = preamp.round() as i32;
    if offset < OFFSET_MIN || offset > OFFSET_MAX {
        warnings.push(format!(
            "Preamp {preamp:.1} dB clamped to {OFFSET_MIN}..{OFFSET_MAX} dB"
        ));
    }
    let mut preset = Preset {
        name: name.into(),
        bands,
        offset,
    };
    normalise(&mut preset);
    Ok(Imported { preset, warnings })
}

fn number_after(s: &str, key: &str) -> Option<f64> {
    s[s.find(key)? + key.len()..]
        .split_whitespace()
        .next()?
        .replace(',', ".")
        .parse()
        .ok()
}

pub fn export_text(p: &Preset) -> String {
    let mut s = format!("Preamp: {:.1} dB\n", p.offset as f64);
    for (i, b) in p.bands.iter().enumerate() {
        let state = if b.enabled { "ON" } else { "OFF" };
        let t = match b.kind {
            FilterType::Peak => "PK",
            FilterType::LowShelf => "LSC",
            FilterType::HighShelf => "HSC",
            FilterType::LowPass => "LPQ",
            FilterType::HighPass => "HPQ",
        };
        if b.kind.has_gain() {
            s += &format!(
                "Filter {}: {state} {t} Fc {:.0} Hz Gain {:.1} dB Q {:.2}\n",
                i + 1,
                b.freq,
                b.gain,
                b.q
            );
        } else {
            s += &format!(
                "Filter {}: {state} {t} Fc {:.0} Hz Q {:.2}\n",
                i + 1,
                b.freq,
                b.q
            );
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoeq_roundtrip() {
        let txt = "Preamp: -6.4 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\nFilter 2: ON PK Fc 2500 Hz Gain -3.1 dB Q 1.41\nFilter 3: ON HSC Fc 10000 Hz Gain -12.0 dB Q 0.7\n";
        let imp = import_text("x", txt).unwrap();
        assert_eq!(imp.preset.offset, -6);
        assert_eq!(imp.preset.bands[0].kind, FilterType::LowShelf);
        assert_eq!(imp.preset.bands[2].gain, -10.0);
        assert!(!imp.preset.bands[5].enabled);
        let again = import_text("x", &export_text(&imp.preset)).unwrap();
        assert_eq!(again.preset.bands[0], imp.preset.bands[0]);
    }
}
