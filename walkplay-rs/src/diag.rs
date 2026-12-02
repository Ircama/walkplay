//! Tiny diagnostic log at %APPDATA%\WalkPlayEQ\walkplay.log, so startup
//! problems can be investigated even though the app has no console window.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOCK: Mutex<()> = Mutex::new(());

pub fn path() -> PathBuf {
    crate::presets::config_path().with_file_name("walkplay.log")
}

/// Start a fresh log (keeps the previous run as walkplay.old.log).
pub fn init() {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::rename(&p, p.with_file_name("walkplay.old.log"));
    log(&format!(
        "WalkPlay EQ {} starting ({} {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    std::panic::set_hook(Box::new(|info| {
        log(&format!("PANIC: {info}"));
        crate::fatal(&format!(
            "WalkPlay EQ crashed:\n\n{info}\n\nDetails are in {}",
            path().display()
        ));
    }));
}

pub fn log(msg: &str) {
    let _g = LOCK.lock();
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path())
    {
        let _ = writeln!(f, "[{t:.3}] {msg}");
    }
}
