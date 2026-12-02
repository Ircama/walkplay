# WalkPlay EQ (Rust)

A native Windows 11 app for WalkPlay-based USB DAC dongles: an 8-band parametric EQ, pre-gain, DAC filter and channel settings. It's a Rust port of the [WalkPlay PEQ web app](https://github.com/Ircama/walkplay).

The web app needs Chrome/Edge with WebHID. This app talks to the dongle directly over USB HID, so there's no browser, server or internet connection involved. It's a single portable `.exe` (about 6 MB) that only uses DLLs built into Windows.

Tested design target: **CB chip family**, for example the TTGK Hi-MAX dongle with a CB1200AU DAC.

## Features

- **8-band parametric EQ**: peak, low/high shelf, low/high pass. Frequency 20 Hz–20 kHz, Q 0.1–10, gain ±10 dB.
- **Interactive response graph**: drag a band's dot to set frequency and gain, and scroll over it to change Q. The graph shows each band's curve and the combined curve.
- **Live preview**: edits go to the dongle as you make them (held in RAM). **Save to device** writes them to the dongle's flash so they survive unplugging.
- **Pre-gain** (the "DAC EQ volume" slider), -16 to +6 dB, with a warning when the EQ might clip.
- **Presets**: five built-in presets, plus your own saved presets.
- **AutoEQ / Equalizer APO import and export** (`ParametricEQ.txt`), so you can load headphone corrections from [AutoEQ](https://autoeq.app).
- **DAC settings**:
  - Digital filter (FAST-LL, FAST-PC, SLOW-LL, SLOW-PC, NON-OS)
  - Class-H/Class-AB working mode
  - Low/High output gain
  - L/R channel balance
  - Noise reduction (ENC), on devices that have it
  - Factory reset
- **HID log**: every TX/RX report with a timestamp, which helps with debugging or adding support for new devices.

Settings and presets are saved to `%APPDATA%\WalkPlayEQ\settings.json`.

## Using it

1. Plug in the dongle and run `WalkPlayEQ.exe`. No driver is needed, because Windows' built-in HID driver handles it.
2. Pick the device from the list and click **Connect**. If it isn't listed, tick **All HID**. If it shows up more than once, choose the entry whose usage page is `FFxx` (vendor-defined).
3. Edit the EQ. With **Live preview** on, you hear each change straight away. Click **Save to device** to keep it.

The dongle can't send its stored EQ back to the computer. The app shows the last EQ you worked on, and the status bar tells you when it hasn't been sent to the dongle yet.

Windows SmartScreen may warn the first time you run the exe, because it isn't code-signed. Click **More info → Run anyway**.

### Troubleshooting

- **No window appears:** check `%APPDATA%\WalkPlayEQ\walkplay.log`. It records each startup step and any error, and the previous run is kept in `walkplay.old.log`. Startup errors (for example OpenGL problems) and crashes also show a message box.
- **"Scanning USB devices is taking a long time":** another USB device isn't answering HID queries. The app stays usable while it waits. By default it only queries WalkPlay vendor IDs, so avoid ticking **All HID** unless you need it.

## Building

On Windows, with the stable [Rust toolchain](https://rustup.rs) (MSVC):

```powershell
cargo build --release
# -> target\release\WalkPlayEQ.exe
```

Run the protocol tests with `cargo test`. They check the Rust EQ maths byte-for-byte against the original app, including its hard-coded factory-reset packets.

To cross-compile from Linux with mingw-w64:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu \
  --config 'target.x86_64-pc-windows-gnu.linker="x86_64-w64-mingw32-gcc"'
```

`.github/workflows/build.yml` builds the exe on GitHub Actions. `installer/WalkPlayEQ.iss` is an optional [Inno Setup](https://jrsoftware.org/isinfo.php) script that makes an installer with a Start-menu shortcut.

## Protocol notes

These were reverse-engineered from the obfuscated web bundle:

- Every message is HID output report `0x4B`.
- **EQ band** `01 09 18 00 <band> 00 00` is followed by 20 bytes of biquad coefficients: b0, b1, b2, −a1, −a2, each a little-endian Q30 int32, designed for 96 kHz. After the coefficients come freq (u16), Q×256 (u16), gain×256 (i16), filter type, pre-gain and tag.
- **Commit to RAM** is `01 0A 04 00 00 FF FF`. **Save to flash** is `01 01 00`.
- **Pre-gain** is `01 03 02 00 <dB>`. **DAC filter** is `01 11 01 <1-5>`. **Work mode** is `01 1D 01 <0/1>`. **Gain mode** is `01 19 01 <0/1>`. **Balance** is `01 16 04 …`.
- **Reads** are `80 0C` (firmware), `80 09 00` (EQ tag), `80 11` (filter), `80 1D` (work mode), `80 19` (gain mode) and `80 16 02 <ch> 00` (balance). Each answer arrives as an input report.

### Differences from the web app

- The original high-shelf filter used the wrong fixed-point scale for CB chips (Q27 instead of Q30), which made the band about 18 dB too quiet. It also couldn't cut, because negative gain only flipped the polarity. The original low shelf ignored Q. Both shelves here use the standard RBJ cookbook formulas with Q, so AutoEQ imports come out as intended.
- Peak, low-pass and high-pass match the original exactly.
- Online features (WalkPlay account, cloud presets), the firmware updater and the remote `hidws` WebSocket mode aren't included.
- The original also supports other chip families (KT02H20, KT0231H, KT1213, CB1100AU and CB1300D), which use different packet formats. Only the CB family is implemented here. You can watch an unsupported device's traffic in the HID log.

## Disclaimer

This project isn't affiliated with WalkPlay or TTGK, and you use it at your own risk. Writing EQ data and settings to a device's flash is what the official app does too.
