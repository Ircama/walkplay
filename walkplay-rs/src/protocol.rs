//! WalkPlay "CB" chip-family HID protocol (CB1200AU and compatible dongles).
//!
//! Reverse-engineered from the WalkPlay PEQ web app vendored in
//! <https://github.com/Ircama/walkplay>. All traffic is HID output report
//! `0x4B` (75). EQ bands are uploaded as biquad coefficients in Q30 fixed point
//! (the DSP runs at a fixed 96 kHz), followed by the human-readable parameters.

use serde::{Deserialize, Serialize};

/// HID report ID used for every command and response.
pub const REPORT_ID: u8 = 0x4B;
/// Sample rate the DSP coefficients are computed for.
pub const DSP_FS: f64 = 96_000.0;
/// Number of EQ bands on CB-family devices.
pub const NUM_BANDS: usize = 8;
/// Vendor IDs the original app scans for.
pub const VENDOR_IDS: [u16; 11] = [
    0x3302, 0x0762, 0x35D8, 0x2FC6, 0x0104, 0xB44D, 0x0661, 0x0666, 0x0D8C, 0x0663, 0x0C3C,
];

pub const GAIN_MIN: f64 = -10.0;
pub const GAIN_MAX: f64 = 10.0;
pub const Q_MIN: f64 = 0.1;
pub const Q_MAX: f64 = 10.0;
pub const FREQ_MIN: f64 = 20.0;
pub const FREQ_MAX: f64 = 20_000.0;
/// "DAC EQ volume" (pre-gain) range in dB.
pub const OFFSET_MIN: i32 = -16;
pub const OFFSET_MAX: i32 = 6;
pub const BALANCE_MAX: i32 = 15;

const Q30: f64 = 1_073_741_824.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterType {
    LowShelf = 1,
    Peak = 2,
    HighShelf = 3,
    LowPass = 4,
    HighPass = 5,
}

impl FilterType {
    pub const ALL: [FilterType; 5] = [
        FilterType::Peak,
        FilterType::LowShelf,
        FilterType::HighShelf,
        FilterType::LowPass,
        FilterType::HighPass,
    ];
    pub fn short(self) -> &'static str {
        match self {
            FilterType::LowShelf => "LS",
            FilterType::Peak => "PK",
            FilterType::HighShelf => "HS",
            FilterType::LowPass => "LP",
            FilterType::HighPass => "HP",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            FilterType::LowShelf => "Low shelf",
            FilterType::Peak => "Peak",
            FilterType::HighShelf => "High shelf",
            FilterType::LowPass => "Low pass",
            FilterType::HighPass => "High pass",
        }
    }
    pub fn has_gain(self) -> bool {
        !matches!(self, FilterType::LowPass | FilterType::HighPass)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub kind: FilterType,
    pub freq: f64,
    pub q: f64,
    pub gain: f64,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

impl Band {
    pub fn new(kind: FilterType, freq: f64, q: f64, gain: f64) -> Self {
        Band {
            kind,
            freq,
            q,
            gain,
            enabled: true,
        }
    }
    /// The band as it is sent to the device: a disabled band becomes a flat peak.
    pub fn effective(&self) -> Band {
        if self.enabled {
            self.clamped()
        } else {
            Band::new(
                FilterType::Peak,
                self.freq.round().clamp(FREQ_MIN, FREQ_MAX),
                self.q,
                0.0,
            )
        }
    }
    pub fn clamped(&self) -> Band {
        Band {
            kind: self.kind,
            freq: self.freq.round().clamp(FREQ_MIN, FREQ_MAX),
            q: self.q.clamp(Q_MIN, Q_MAX),
            gain: self.gain.clamp(GAIN_MIN, GAIN_MAX),
            enabled: self.enabled,
        }
    }
}

/// Factory "PURE" preset of the original app.
pub fn default_bands() -> Vec<Band> {
    [50.0, 200.0, 500.0, 1000.0, 2500.0, 5000.0, 10000.0, 15000.0]
        .iter()
        .map(|&f| Band::new(FilterType::Peak, f, 0.75, 0.0))
        .collect()
}

/// Normalised biquad (a0 == 1).
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    pub b: [f64; 3],
    pub a: [f64; 3],
}

impl Biquad {
    /// RBJ "Audio EQ Cookbook" designs, matching the original app for
    /// peak / low-pass / high-pass bit-for-bit. Shelves use the cookbook Q form
    /// (the web app ignored Q on low shelves and could not cut on high shelves).
    pub fn design(kind: FilterType, f: f64, q: f64, gain: f64, fs: f64) -> Biquad {
        let w = std::f64::consts::PI * 2.0 * f / fs;
        let (sn, cs) = (w.sin(), w.cos());
        let alpha = sn / (q * 2.0);
        match kind {
            FilterType::Peak => {
                let a = (10f64.powf(gain / 20.0)).sqrt();
                let d = 1.0 + alpha / a;
                Biquad {
                    b: [(1.0 + alpha * a) / d, cs * -2.0 / d, (1.0 - alpha * a) / d],
                    a: [1.0, cs * -2.0 / d, (1.0 - alpha / a) / d],
                }
            }
            FilterType::LowPass => {
                let u = 1.0 + alpha;
                Biquad {
                    b: [(1.0 - cs) / 2.0 / u, (1.0 - cs) / u, (1.0 - cs) / 2.0 / u],
                    a: [1.0, cs * -2.0 / u, (1.0 - alpha) / u],
                }
            }
            FilterType::HighPass => {
                let u = 1.0 + alpha;
                Biquad {
                    b: [(1.0 + cs) / 2.0 / u, -(1.0 + cs) / u, (1.0 + cs) / 2.0 / u],
                    a: [1.0, cs * -2.0 / u, (1.0 - alpha) / u],
                }
            }
            FilterType::LowShelf | FilterType::HighShelf => {
                let a = 10f64.powf(gain / 40.0);
                let k = 2.0 * a.sqrt() * alpha;
                let (b0, b1, b2, a0, a1, a2) = if kind == FilterType::LowShelf {
                    (
                        a * ((a + 1.0) - (a - 1.0) * cs + k),
                        2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                        a * ((a + 1.0) - (a - 1.0) * cs - k),
                        (a + 1.0) + (a - 1.0) * cs + k,
                        -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                        (a + 1.0) + (a - 1.0) * cs - k,
                    )
                } else {
                    (
                        a * ((a + 1.0) + (a - 1.0) * cs + k),
                        -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                        a * ((a + 1.0) + (a - 1.0) * cs - k),
                        (a + 1.0) - (a - 1.0) * cs + k,
                        2.0 * ((a - 1.0) - (a + 1.0) * cs),
                        (a + 1.0) - (a - 1.0) * cs - k,
                    )
                };
                Biquad {
                    b: [b0 / a0, b1 / a0, b2 / a0],
                    a: [1.0, a1 / a0, a2 / a0],
                }
            }
        }
    }

    pub fn for_band(b: &Band) -> Biquad {
        let e = b.effective();
        Biquad::design(e.kind, e.freq, e.q, e.gain, DSP_FS)
    }

    /// Magnitude response in dB at frequency `f`.
    pub fn magnitude_db(&self, f: f64, fs: f64) -> f64 {
        let w = std::f64::consts::PI * 2.0 * f / fs;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b[0] + self.b[1] * c1 + self.b[2] * c2;
        let ni = -(self.b[1] * s1 + self.b[2] * s2);
        let dr = self.a[0] + self.a[1] * c1 + self.a[2] * c2;
        let di = -(self.a[1] * s1 + self.a[2] * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di))
            .max(1e-30)
            .log10()
    }

    /// The 20 coefficient bytes the device expects: b0, b1, b2, -a1, -a2 as
    /// little-endian Q30 int32 (wrapping like JavaScript's bit operators).
    pub fn to_bytes(&self) -> [u8; 20] {
        let q = |x: f64| js_round(x * Q30);
        let vals = [
            q(self.b[0]),
            q(self.b[1]),
            q(self.b[2]),
            -q(self.a[1]),
            -q(self.a[2]),
        ];
        let mut out = [0u8; 20];
        for (i, v) in vals.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&(*v as i32).to_le_bytes());
        }
        out
    }
}

/// JavaScript `Math.round` (half rounds towards +infinity).
fn js_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// One 36-byte EQ band upload packet (without the report ID).
pub fn eq_band_packet(index: usize, band: &Band, offset: i32, tag: u8) -> [u8; 36] {
    let e = band.effective();
    let coeffs = Biquad::design(e.kind, e.freq, e.q, e.gain, DSP_FS).to_bytes();
    let mut v = [0u8; 36];
    v[0] = 1;
    v[1] = 9;
    v[2] = 24;
    v[4] = index as u8;
    v[7..27].copy_from_slice(&coeffs);
    let f = e.freq as i32;
    let q = js_round(e.q * 256.0) as i32;
    let g = js_round(e.gain * 256.0) as i32;
    v[27..29].copy_from_slice(&(f as u16).to_le_bytes());
    v[29..31].copy_from_slice(&(q as u16).to_le_bytes());
    v[31..33].copy_from_slice(&(g as i16).to_le_bytes());
    v[33] = e.kind as u8;
    v[34] = offset as i8 as u8;
    v[35] = tag;
    v
}

/// Commands understood by CB-family devices (payloads without report ID).
pub mod cmd {
    use super::*;

    pub fn read_version() -> Vec<u8> {
        vec![0x80, 12]
    }
    pub fn read_eq_tag() -> Vec<u8> {
        vec![0x80, 9, 0]
    }
    pub fn read_filter() -> Vec<u8> {
        vec![0x80, 17]
    }
    pub fn read_work_mode() -> Vec<u8> {
        vec![0x80, 29]
    }
    pub fn read_gain_mode() -> Vec<u8> {
        vec![0x80, 25]
    }
    pub fn read_balance() -> Vec<Vec<u8>> {
        vec![vec![0x80, 22, 2, 0, 0], vec![0x80, 22, 2, 1, 0]]
    }
    pub fn read_mic_gain() -> Vec<u8> {
        vec![0x80, 2, 0]
    }
    pub fn read_enc() -> Vec<u8> {
        vec![0x80, 27, 0]
    }

    /// Make the uploaded EQ active (RAM only, lost on unplug).
    pub fn commit_ram() -> Vec<u8> {
        vec![1, 10, 4, 0, 0, 255, 255]
    }
    /// Persist current settings to flash.
    pub fn save_flash() -> Vec<u8> {
        vec![1, 1, 0]
    }
    /// DAC EQ volume / pre-gain, -16..=6 dB.
    pub fn set_offset(db: i32) -> Vec<u8> {
        vec![1, 3, 2, 0, db.clamp(OFFSET_MIN, OFFSET_MAX) as i8 as u8]
    }
    /// DAC digital reconstruction filter, see [`DAC_FILTERS`].
    pub fn select_filter(index: u8) -> Vec<u8> {
        vec![1, 17, 1, index + 1]
    }
    /// 0 = Class-H, 1 = Class-AB.
    pub fn set_work_mode(mode: u8) -> Vec<u8> {
        vec![1, 29, 1, mode]
    }
    /// 1 = low, 2 = high (3 = medium on some models).
    pub fn set_gain_mode(mode: u8) -> Vec<u8> {
        vec![1, 25, 1, mode.clamp(1, 3) - 1]
    }
    /// Channel balance: negative attenuates the right channel, positive the left.
    pub fn set_balance(value: i32) -> Vec<Vec<u8>> {
        let v = value.clamp(-BALANCE_MAX, BALANCE_MAX);
        let att = |x: i32| (-x) as i8 as u8;
        if v < 0 {
            vec![vec![1, 22, 4, 1, 0, att(-v), 0], vec![1, 22, 4, 0, 0, 0, 0]]
        } else if v > 0 {
            vec![vec![1, 22, 4, 1, 0, 0, 0], vec![1, 22, 4, 0, 0, att(v), 0]]
        } else {
            vec![vec![1, 22, 4, 0, 1, 0, 0], vec![1, 22, 4, 0, 0, 0, 0]]
        }
    }
    pub fn set_mic_gain(db: i32) -> Vec<u8> {
        vec![1, 2, 2, 0x80, db as i8 as u8]
    }
    pub fn set_enc(on: bool) -> Vec<u8> {
        vec![1, 27, 1, on as u8]
    }

    /// Full sequence of the original "reset device" button.
    pub fn factory_reset() -> Vec<Vec<u8>> {
        let mut v: Vec<Vec<u8>> = default_bands()
            .iter()
            .enumerate()
            .map(|(i, b)| eq_band_packet(i, b, 0, 1).to_vec())
            .collect();
        v.push(vec![1, 5, 0]);
        v.push(vec![1, 23, 0]);
        v.push(commit_ram());
        v.push(save_flash());
        v.push(set_offset(0));
        v
    }
}

pub const DAC_FILTERS: [(&str, &str); 5] = [
    ("FAST-LL", "Fast roll-off, low latency"),
    ("FAST-PC", "Fast roll-off, phase compensated"),
    ("SLOW-LL", "Slow roll-off, low latency"),
    ("SLOW-PC", "Slow roll-off, phase compensated"),
    ("NON-OS", "Non-oversampling"),
];

/// Decoded device responses.
#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    Version(String),
    EqTag(u8),
    MicGain(i32),
    Enc(bool),
    Filter(u8),
    WorkMode(u8),
    GainMode(u8),
    Balance(i32),
}

/// Parse an input report payload (report ID already stripped).
pub fn parse_response(e: &[u8]) -> Option<Response> {
    if e.len() < 2 {
        return None;
    }
    let at = |i: usize| e.get(i).copied().unwrap_or(0);
    Some(match e[1] {
        12 => Response::Version(
            e.iter()
                .skip(3)
                .take(3)
                .take_while(|&&c| c > 0)
                .map(|&c| c as char)
                .collect(),
        ),
        9 => Response::EqTag(at(35)),
        2 => Response::MicGain(at(4) as i8 as i32),
        27 => Response::Enc(at(3) == 1),
        17 => Response::Filter(at(3).saturating_sub(1)),
        29 => Response::WorkMode(at(3)),
        25 => Response::GainMode(at(3) + 1),
        22 => {
            let r = at(5);
            if r == 0 {
                return None;
            }
            let r = 256 - r as i32;
            Response::Balance(if at(3) == 0 { r } else { -r })
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packets hard-coded in the original app's resetDevice().
    const RESET: [[u8; 36]; 8] = [
        [
            1, 9, 24, 0, 0, 0, 0, 0, 0, 0, 64, 13, 130, 71, 128, 197, 170, 184, 63, 243, 125, 184,
            127, 59, 85, 71, 192, 50, 0, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 1, 0, 0, 0, 0, 0, 64, 131, 65, 30, 129, 241, 134, 228, 62, 125, 190, 225,
            126, 15, 121, 27, 193, 200, 0, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 2, 0, 0, 0, 0, 0, 64, 207, 171, 204, 130, 174, 127, 68, 61, 49, 84, 51,
            125, 82, 128, 187, 194, 244, 1, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 3, 0, 0, 0, 0, 0, 64, 112, 73, 156, 133, 209, 240, 166, 58, 144, 182, 99,
            122, 47, 15, 89, 197, 232, 3, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 4, 0, 0, 0, 0, 0, 64, 72, 183, 20, 142, 224, 20, 118, 51, 184, 72, 235,
            113, 32, 235, 137, 204, 196, 9, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 5, 0, 0, 0, 0, 0, 64, 119, 218, 46, 156, 24, 64, 105, 41, 137, 37, 209,
            99, 232, 191, 150, 214, 136, 19, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 6, 0, 0, 0, 0, 0, 64, 254, 37, 196, 183, 4, 120, 12, 27, 2, 218, 59, 72,
            252, 135, 243, 228, 16, 39, 192, 0, 0, 0, 2, 0, 1,
        ],
        [
            1, 9, 24, 0, 7, 0, 0, 0, 0, 0, 64, 123, 122, 63, 210, 89, 251, 89, 18, 133, 133, 192,
            45, 167, 4, 166, 237, 152, 58, 192, 0, 0, 0, 2, 0, 1,
        ],
    ];

    #[test]
    fn reproduces_factory_reset_packets() {
        for (i, b) in default_bands().iter().enumerate() {
            assert_eq!(eq_band_packet(i, b, 0, 1), RESET[i], "band {i}");
        }
    }

    #[test]
    fn matches_original_js_filters() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../vectors.json")).unwrap();
        for (name, kind) in [
            ("peak", FilterType::Peak),
            ("lowpass", FilterType::LowPass),
            ("highpass", FilterType::HighPass),
        ] {
            for c in v[name].as_array().unwrap() {
                let (f, q, g) = (
                    c["f"].as_f64().unwrap(),
                    c["q"].as_f64().unwrap(),
                    c["g"].as_f64().unwrap(),
                );
                let want: Vec<u8> = c["bytes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_u64().unwrap() as u8)
                    .collect();
                let got = Biquad::design(kind, f, q, g, DSP_FS).to_bytes();
                assert_eq!(got.to_vec(), want, "{name} f={f} q={q} g={g}");
            }
        }
    }

    #[test]
    fn shelves_reach_their_gain() {
        for g in [-8.0, 6.0] {
            let ls = Biquad::design(FilterType::LowShelf, 200.0, 0.707, g, DSP_FS);
            assert!((ls.magnitude_db(10.0, DSP_FS) - g).abs() < 0.1);
            assert!(ls.magnitude_db(20_000.0, DSP_FS).abs() < 0.2);
            let hs = Biquad::design(FilterType::HighShelf, 4000.0, 0.707, g, DSP_FS);
            assert!((hs.magnitude_db(40_000.0, DSP_FS) - g).abs() < 0.2);
            assert!(hs.magnitude_db(20.0, DSP_FS).abs() < 0.1);
        }
    }

    #[test]
    fn parses_responses() {
        assert_eq!(
            parse_response(&[0x80, 12, 3, b'1', b'.', b'2', 0]),
            Some(Response::Version("1.2".into()))
        );
        assert_eq!(parse_response(&[0x80, 17, 1, 3]), Some(Response::Filter(2)));
        assert_eq!(
            parse_response(&[0x80, 22, 2, 1, 0, 251]),
            Some(Response::Balance(-5))
        );
        assert_eq!(
            parse_response(&[0x80, 25, 1, 1]),
            Some(Response::GainMode(2))
        );
    }

    #[test]
    fn negative_values_encode_like_js() {
        assert_eq!(cmd::set_offset(-3), vec![1, 3, 2, 0, 253]);
        assert_eq!(cmd::set_balance(-4)[0], vec![1, 22, 4, 1, 0, 252, 0]);
        let p = eq_band_packet(2, &Band::new(FilterType::Peak, 1000.0, 1.0, -2.5), -2, 0);
        assert_eq!(&p[31..35], &[0x80, 0xFD, 2, 254]);
    }
}
