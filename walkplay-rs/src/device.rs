//! USB HID transport: enumeration plus a background I/O thread per connection.

use crate::protocol::{self, Response, REPORT_ID, VENDOR_IDS};
use hidapi::HidApi;
use std::ffi::CString;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceEntry {
    pub path: CString,
    pub vid: u16,
    pub pid: u16,
    pub product: String,
    pub manufacturer: String,
    pub usage_page: u16,
    pub usage: u16,
    pub interface: i32,
    pub known_vendor: bool,
}

impl DeviceEntry {
    pub fn label(&self) -> String {
        let name = if self.product.is_empty() {
            "USB HID device".to_string()
        } else {
            self.product.clone()
        };
        format!(
            "{name}  [{:04X}:{:04X}  if{} · page {:04X}]",
            self.vid, self.pid, self.interface, self.usage_page
        )
    }
    /// Higher is a better guess for the vendor-specific control interface.
    fn score(&self) -> i32 {
        let mut s = 0;
        if self.known_vendor {
            s += 100;
        }
        if self.usage_page >= 0xFF00 {
            s += 50;
        }
        if self.usage_page == 0x000C {
            s -= 20; // consumer-control (volume keys) collection
        }
        s
    }
}

/// List HID collections, best candidates first.
///
/// Blocking: some USB devices answer HID queries very slowly (or never), so this
/// must only be called from a background thread (see [`Scanner`]). Unless
/// `show_all` is set, only devices with known WalkPlay vendor IDs are queried,
/// which avoids touching unrelated (possibly unresponsive) peripherals.
pub fn enumerate(show_all: bool) -> Result<Vec<DeviceEntry>, String> {
    let api = if show_all {
        HidApi::new().map_err(|e| e.to_string())?
    } else {
        // new_without_enumerate is the only way to skip the full-system scan that
        // HidApi::new() always does; its global flag only affects libusb builds.
        #[allow(deprecated)]
        let mut api = HidApi::new_without_enumerate().map_err(|e| e.to_string())?;
        for vid in VENDOR_IDS {
            if let Err(e) = api.add_devices(vid, 0) {
                crate::diag::log(&format!("add_devices({vid:04X}) failed: {e}"));
            }
        }
        api
    };
    let mut v: Vec<DeviceEntry> = api
        .device_list()
        .map(|d| DeviceEntry {
            path: d.path().to_owned(),
            vid: d.vendor_id(),
            pid: d.product_id(),
            product: d.product_string().unwrap_or("").trim().to_string(),
            manufacturer: d.manufacturer_string().unwrap_or("").trim().to_string(),
            usage_page: d.usage_page(),
            usage: d.usage(),
            interface: d.interface_number(),
            known_vendor: VENDOR_IDS.contains(&d.vendor_id()),
        })
        .filter(|d| show_all || d.known_vendor)
        .collect();
    v.sort_by(|a, b| b.score().cmp(&a.score()).then(a.label().cmp(&b.label())));
    v.dedup_by(|a, b| a.path == b.path);
    Ok(v)
}

/// Runs [`enumerate`] on a worker thread so the UI never blocks on USB.
#[derive(Default)]
pub struct Scanner {
    rx: Option<Receiver<Result<Vec<DeviceEntry>, String>>>,
    started: Option<Instant>,
}

impl Scanner {
    /// Start a scan unless one is already running.
    pub fn start(&mut self, show_all: bool, repaint: impl Fn() + Send + 'static) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("hid-scan".into())
            .spawn(move || {
                let t0 = Instant::now();
                let r = enumerate(show_all);
                let ms = t0.elapsed().as_millis();
                match &r {
                    Ok(v) => {
                        // log only interesting scans: slow ones or a changed device count
                        static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
                        if LAST.swap(v.len(), Ordering::Relaxed) != v.len() || ms > 500 {
                            crate::diag::log(&format!(
                                "scan (all={show_all}) found {} in {ms} ms",
                                v.len()
                            ));
                        }
                    }
                    Err(e) => crate::diag::log(&format!("scan failed after {ms} ms: {e}")),
                }
                let _ = tx.send(r);
                repaint();
            });
        match spawned {
            Ok(_) => {
                self.rx = Some(rx);
                self.started = Some(Instant::now());
            }
            Err(e) => crate::diag::log(&format!("could not start scan thread: {e}")),
        }
    }

    /// Finished scan result, if any.
    pub fn poll(&mut self) -> Option<Result<Vec<DeviceEntry>, String>> {
        let r = self.rx.as_ref()?.try_recv();
        match r {
            Ok(v) => {
                self.rx = None;
                Some(v)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                Some(Err("scan thread stopped unexpectedly".into()))
            }
        }
    }

    pub fn running_for(&self) -> Option<Duration> {
        self.rx.as_ref().and(self.started.map(|t| t.elapsed()))
    }
}

#[derive(Clone, Debug)]
pub enum Dir {
    Tx,
    Rx,
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub at: Instant,
    pub dir: Dir,
    pub text: String,
}

pub enum Event {
    Log(LogEntry),
    Response(Response),
    Disconnected(String),
}

enum Cmd {
    Write(Vec<u8>),
    Close,
}

pub struct Connection {
    #[allow(dead_code)]
    pub entry: DeviceEntry,
    tx: Sender<Cmd>,
    pub events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Connection {
    pub fn open(
        entry: &DeviceEntry,
        repaint: impl Fn() + Send + 'static,
    ) -> Result<Connection, String> {
        // open by path without re-enumerating every HID device on the system
        #[allow(deprecated)]
        let api = HidApi::new_without_enumerate().map_err(|e| e.to_string())?;
        let dev = api
            .open_path(&entry.path)
            .map_err(|e| format!("Could not open device: {e}"))?;
        let (tx, rx_cmd) = mpsc::channel::<Cmd>();
        let (tx_ev, events) = mpsc::channel::<Event>();
        let thread = std::thread::Builder::new()
            .name("hid-io".into())
            .spawn(move || {
                let _api = api; // keep the HID context alive for the device's lifetime
                let log = |dir: Dir, text: String| {
                    let _ = tx_ev.send(Event::Log(LogEntry {
                        at: Instant::now(),
                        dir,
                        text,
                    }));
                };
                let mut buf = [0u8; 256];
                loop {
                    // drain queued writes first
                    loop {
                        match rx_cmd.try_recv() {
                            Ok(Cmd::Write(data)) => {
                                let mut report = Vec::with_capacity(data.len() + 1);
                                report.push(REPORT_ID);
                                report.extend_from_slice(&data);
                                match dev.write(&report) {
                                    Ok(_) => log(Dir::Tx, hex(&data)),
                                    Err(e) => {
                                        log(Dir::Error, format!("write failed: {e}"));
                                        let _ = tx_ev.send(Event::Disconnected(e.to_string()));
                                        repaint();
                                        return;
                                    }
                                }
                                // small gap so the DSP keeps up with bursts of EQ packets
                                std::thread::sleep(Duration::from_millis(4));
                            }
                            Ok(Cmd::Close) | Err(TryRecvError::Disconnected) => return,
                            Err(TryRecvError::Empty) => break,
                        }
                    }
                    match dev.read_timeout(&mut buf, 15) {
                        Ok(0) => {}
                        Ok(n) => {
                            // Windows includes the report ID; WebHID (and the parser) don't.
                            let data = if buf[0] == REPORT_ID {
                                &buf[1..n]
                            } else {
                                &buf[..n]
                            };
                            log(Dir::Rx, hex(data));
                            if let Some(r) = protocol::parse_response(data) {
                                let _ = tx_ev.send(Event::Response(r));
                            }
                            repaint();
                        }
                        Err(e) => {
                            log(Dir::Error, format!("read failed: {e}"));
                            let _ = tx_ev.send(Event::Disconnected(e.to_string()));
                            repaint();
                            return;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Connection {
            entry: entry.clone(),
            tx,
            events,
            thread: Some(thread),
        })
    }

    pub fn send(&self, data: Vec<u8>) {
        let _ = self.tx.send(Cmd::Write(data));
    }

    pub fn send_all(&self, packets: impl IntoIterator<Item = Vec<u8>>) {
        for p in packets {
            self.send(p);
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Close);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
