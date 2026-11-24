// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-hid: keyboards and mice paired with (or plugged into) the Frame, for the Mac session (ADR 0005).
//!
//! An XR app gets no desktop keyboard focus, so we read the devices directly (evdev; `steamos` is in group
//! `input`). One thread polls every device and rescans for new ones every 2 s (Bluetooth devices come and go).
//! Only real USB and Bluetooth keyboards and mice are used: never Valve's or virtual (uinput) devices, so Steam's
//! own input keeps working. Each device is grabbed (EVIOCGRAB) while input goes to the Mac, so SteamOS does not
//! also act on it; the kernel drops the grab when the app ends, also on a crash.
//!
//! Ctrl + Alt + Super + Escape (Ctrl + Option + Command + Escape on a Mac keyboard) stops sending input to the Mac
//! and releases the grab; the same keys start it again.

pub mod keymap;

use std::collections::HashSet;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use evdev::{EventSummary, KeyCode, RelativeAxisCode, SynchronizationCode};
use tracing::{debug, info, warn};

pub use keymap::{KeyMapper, KeyboardLayout};

/// Apple pointer button bits (pippin `proto::messages`).
pub const BUTTON_LEFT: u8 = 1;
pub const BUTTON_RIGHT: u8 = 2;
pub const BUTTON_MIDDLE: u8 = 4;

/// Input for the Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidEvent {
    Key { down: bool, keysym: u32 },
    /// Relative mouse motion, in mouse counts (one report).
    Motion { dx: i32, dy: i32 },
    /// A mouse button (Apple bit) went down or up.
    Button { button: u8, down: bool },
    /// Wheel notches, positive is up (away from the user).
    Wheel(i32),
    /// Input stopped (false) or started (true) going to the Mac. On false, release any held buttons.
    Forwarding(bool),
}

#[derive(Clone, Debug)]
pub struct HidOptions {
    pub layout: KeyboardLayout,
    pub keyboards: bool,
    pub mice: bool,
}

/// The reader thread; stops on drop.
pub struct Hid {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    rx: Receiver<HidEvent>,
    layouts: Sender<KeyboardLayout>,
}

impl Hid {
    /// Starts reading. Fails if the keyboard layout does not compile (a wrong name), so the user sees it at once.
    pub fn start(opts: HidOptions) -> Result<Self> {
        let probe = KeyMapper::new(&opts.layout)?;
        info!("keyboard layout: {}", probe.layout_name());
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = unbounded();
        let (layouts, layout_rx) = unbounded();
        let s = stop.clone();
        let thread = std::thread::Builder::new().name("hid".into())
            .spawn(move || Reader::new(opts, tx, layout_rx).run(&s))
            .context("starting the input thread")?;
        Ok(Self { stop, thread: Some(thread), rx, layouts })
    }

    pub fn events(&self) -> &Receiver<HidEvent> {
        &self.rx
    }

    /// Changes the keyboard layout for every keyboard (now and later ones). Held keys are released first. Fails if
    /// the layout does not compile.
    pub fn set_layout(&self, layout: KeyboardLayout) -> Result<()> {
        let probe = KeyMapper::new(&layout)?;
        info!("keyboard layout: {}", probe.layout_name());
        self.layouts.send(layout).context("the input thread has stopped")
    }
}

impl Drop for Hid {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const BUS_USB: u16 = 0x03;
const BUS_BLUETOOTH: u16 = 0x05;
const VENDOR_VALVE: u16 = 0x28de;
const RESCAN: Duration = Duration::from_secs(2);

struct Dev {
    path: PathBuf,
    name: String,
    device: evdev::Device,
    /// Some for a keyboard.
    keys: Option<KeyMapper>,
    mouse: bool,
    dx: i32,
    dy: i32,
}

struct Reader {
    opts: HidOptions,
    tx: Sender<HidEvent>,
    layouts: Receiver<KeyboardLayout>,
    devs: Vec<Dev>,
    /// Paths looked at and not used (so they are not opened again each scan).
    ignored: HashSet<PathBuf>,
    forwarding: bool,
}

impl Reader {
    fn new(opts: HidOptions, tx: Sender<HidEvent>, layouts: Receiver<KeyboardLayout>) -> Self {
        Self { opts, tx, layouts, devs: Vec::new(), ignored: HashSet::new(), forwarding: true }
    }

    /// A new layout from the app: new key mappers for every keyboard.
    fn change_layout(&mut self, layout: KeyboardLayout) {
        let mut released = Vec::new();
        for d in &mut self.devs {
            if let Some(k) = d.keys.as_mut() {
                released.extend(k.release_all());
                match KeyMapper::new(&layout) {
                    Ok(m) => *k = m,
                    Err(e) => warn!("{}: {e:#}", d.name),
                }
            }
        }
        self.send_keys(released);
        self.opts.layout = layout;
    }

    fn run(mut self, stop: &AtomicBool) {
        let mut last_scan: Option<Instant> = None;
        while !stop.load(Ordering::Relaxed) {
            while let Ok(l) = self.layouts.try_recv() {
                self.change_layout(l);
            }
            if last_scan.is_none_or(|t| t.elapsed() >= RESCAN) {
                self.scan();
                last_scan = Some(Instant::now());
            }
            let mut fds: Vec<libc::pollfd> = self.devs.iter()
                .map(|d| libc::pollfd { fd: d.device.as_raw_fd(), events: libc::POLLIN, revents: 0 })
                .collect();
            if fds.is_empty() {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 200) };
            if n <= 0 {
                continue;
            }
            let mut gone = Vec::new();
            for (i, fd) in fds.iter().enumerate() {
                let broken = fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0;
                if broken || (fd.revents & libc::POLLIN != 0 && !self.read(i)) {
                    gone.push(i);
                }
            }
            for i in gone.into_iter().rev() {
                let mut d = self.devs.remove(i);
                info!("input device gone: {} ({})", d.name, d.path.display());
                if let Some(k) = d.keys.as_mut() {
                    self.send_keys(k.release_all());
                }
                if d.mouse && self.forwarding {
                    // The app releases mouse buttons on this.
                    let _ = self.tx.send(HidEvent::Forwarding(false));
                    let _ = self.tx.send(HidEvent::Forwarding(true));
                }
            }
        }
        for d in &mut self.devs {
            if let Some(k) = d.keys.as_mut() {
                let ev = k.release_all();
                for (down, keysym) in ev {
                    let _ = self.tx.send(HidEvent::Key { down, keysym });
                }
            }
        }
    }

    fn send_keys(&self, keys: Vec<(bool, u32)>) {
        if self.forwarding {
            for (down, keysym) in keys {
                let _ = self.tx.send(HidEvent::Key { down, keysym });
            }
        }
    }

    /// Opens keyboards and mice that are not open yet.
    fn scan(&mut self) {
        let open: HashSet<PathBuf> = self.devs.iter().map(|d| d.path.clone()).collect();
        for (path, mut device) in evdev::enumerate() {
            if open.contains(&path) || self.ignored.contains(&path) {
                continue;
            }
            let name = device.name().unwrap_or("?").to_owned();
            let id = device.input_id();
            let bus = id.bus_type().0;
            let keys = device.supported_keys();
            let is_keyboard = keys.is_some_and(|k| [KeyCode::KEY_A, KeyCode::KEY_Z, KeyCode::KEY_ENTER,
                KeyCode::KEY_SPACE].iter().all(|&c| k.contains(c)));
            let is_mouse = keys.is_some_and(|k| k.contains(KeyCode::BTN_LEFT))
                && device.supported_relative_axes()
                    .is_some_and(|r| r.contains(RelativeAxisCode::REL_X) && r.contains(RelativeAxisCode::REL_Y));
            let real = (bus == BUS_USB || bus == BUS_BLUETOOTH) && id.vendor() != VENDOR_VALVE;
            let use_kb = is_keyboard && self.opts.keyboards && real;
            let use_mouse = is_mouse && self.opts.mice && real;
            if !use_kb && !use_mouse {
                debug!("input device not used: {name} ({}, bus {bus:#x}, vendor {:#06x})", path.display(),
                    id.vendor());
                self.ignored.insert(path);
                continue;
            }
            let keys = match use_kb.then(|| KeyMapper::new(&self.opts.layout)).transpose() {
                Ok(k) => k,
                Err(e) => {
                    warn!("{name}: {e:#}");
                    self.ignored.insert(path);
                    continue;
                }
            };
            if let Err(e) = device.set_nonblocking(true) {
                warn!("{name}: {e}");
                self.ignored.insert(path);
                continue;
            }
            if self.forwarding
                && let Err(e) = device.grab()
            {
                warn!("{name}: cannot grab it ({e}); SteamOS also gets its input");
            }
            info!("input device: {name} ({}): {}{}", path.display(), if use_kb { "keyboard " } else { "" },
                if use_mouse { "mouse" } else { "" });
            self.devs.push(Dev { path, name, device, keys, mouse: use_mouse, dx: 0, dy: 0 });
        }
    }

    /// Reads the pending events of device `i`. False when the device is gone.
    fn read(&mut self, i: usize) -> bool {
        let fetched = self.devs[i].device.fetch_events().map(|it| it.map(EventSummary::from).collect::<Vec<_>>());
        let events = match fetched {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return true,
            Err(e) => {
                debug!("{}: {e}", self.devs[i].name);
                return false;
            }
        };
        for ev in events {
            match ev {
                EventSummary::Key(_, code, value) => self.key(i, code, value),
                EventSummary::RelativeAxis(_, axis, value) if self.devs[i].mouse => match axis {
                    RelativeAxisCode::REL_X => self.devs[i].dx += value,
                    RelativeAxisCode::REL_Y => self.devs[i].dy += value,
                    RelativeAxisCode::REL_WHEEL if self.forwarding => {
                        let _ = self.tx.send(HidEvent::Wheel(value));
                    }
                    _ => {}
                },
                EventSummary::Synchronization(_, SynchronizationCode::SYN_REPORT, _) => {
                    let d = &mut self.devs[i];
                    if (d.dx, d.dy) != (0, 0) {
                        if self.forwarding {
                            let _ = self.tx.send(HidEvent::Motion { dx: d.dx, dy: d.dy });
                        }
                        (d.dx, d.dy) = (0, 0);
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn key(&mut self, i: usize, code: KeyCode, value: i32) {
        let button = match code {
            KeyCode::BTN_LEFT => Some(BUTTON_LEFT),
            KeyCode::BTN_RIGHT => Some(BUTTON_RIGHT),
            KeyCode::BTN_MIDDLE => Some(BUTTON_MIDDLE),
            _ => None,
        };
        if let Some(button) = button {
            if self.devs[i].mouse && self.forwarding && value != 2 {
                let _ = self.tx.send(HidEvent::Button { button, down: value == 1 });
            }
            return;
        }
        let Some(k) = self.devs[i].keys.as_mut() else { return };
        if code.code() == keymap::KEY_ESC && value == 1 && k.shortcut_modifiers() == (true, true, true) {
            self.toggle();
            return;
        }
        let out = k.key(code.code(), value);
        self.send_keys(out);
    }

    /// Ctrl + Alt + Super + Escape: stop or start sending input to the Mac.
    fn toggle(&mut self) {
        if self.forwarding {
            let released: Vec<_> = self.devs.iter_mut().filter_map(|d| d.keys.as_mut()).flat_map(|k| k.release_all())
                .collect();
            self.send_keys(released);
            let _ = self.tx.send(HidEvent::Forwarding(false));
            self.forwarding = false;
            for d in &mut self.devs {
                let _ = d.device.ungrab();
            }
            info!("keyboard and mouse: input goes to SteamOS (Ctrl+Alt+Super+Escape sends it to the Mac again)");
        } else {
            for d in &mut self.devs {
                if let Some(k) = d.keys.as_mut() {
                    k.release_all(); // keys pressed meanwhile were never sent
                }
                if let Err(e) = d.device.grab() {
                    warn!("{}: cannot grab it ({e})", d.name);
                }
            }
            self.forwarding = true;
            let _ = self.tx.send(HidEvent::Forwarding(true));
            info!("keyboard and mouse: input goes to the Mac");
        }
    }
}
