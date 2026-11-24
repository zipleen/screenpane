// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-input: turns a controller (aim ray, trigger, a second button, thumbstick) into Mac pointer events.
//!
//! Pure logic, no OpenXR types, so it is unit tested without a headset. Button bits are Apple's (pippin
//! `proto::messages`): left 1, right 2, middle 4, scroll up 8, scroll down 16. One scroll "click" is a press and a
//! release with the scroll bit, as in pippin's desktop UI.

pub use pippin_core::proto::messages::{BTN_LEFT, BTN_RIGHT, BTN_SCROLL_DOWN, BTN_SCROLL_UP};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// Unit quaternion (x, y, z, w), as OpenXR uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };

    /// Rotates `v` by this quaternion.
    pub fn rotate(self, v: Vec3) -> Vec3 {
        // v' = v + 2w (q x v) + 2 q x (q x v)
        let (qx, qy, qz, w) = (self.x, self.y, self.z, self.w);
        let tx = 2.0 * (qy * v.z - qz * v.y);
        let ty = 2.0 * (qz * v.x - qx * v.z);
        let tz = 2.0 * (qx * v.y - qy * v.x);
        Vec3 {
            x: v.x + w * tx + (qy * tz - qz * ty),
            y: v.y + w * ty + (qz * tx - qx * tz),
            z: v.z + w * tz + (qx * ty - qy * tx),
        }
    }
}

/// A controller aim pose: the ray starts at `position` and points along the pose's -Z (OpenXR aim convention).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub position: Vec3,
    pub orientation: Quat,
}

/// The screen: a rectangle facing +Z (toward the user), centred at `center`, in the same space as the rays.
#[derive(Clone, Copy, Debug)]
pub struct Screen {
    pub center: Vec3,
    pub width_m: f32,
    pub height_m: f32,
    /// Canvas size in pixels.
    pub canvas: (u32, u32),
}

impl Screen {
    /// Where the ray hits the screen, as (u, v) in 0..1 (v grows downward), or None if it misses or points away.
    pub fn hit(&self, ray: &Ray) -> Option<(f32, f32)> {
        let d = ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
        if d.z >= -1e-6 {
            return None; // parallel to the screen or pointing away from it
        }
        let t = (self.center.z - ray.position.z) / d.z;
        if t <= 0.0 {
            return None; // the screen is behind the controller
        }
        let px = ray.position.x + d.x * t;
        let py = ray.position.y + d.y * t;
        let u = (px - self.center.x) / self.width_m + 0.5;
        let v = 0.5 - (py - self.center.y) / self.height_m;
        ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((u, v))
    }

    /// Canvas pixel for (u, v).
    pub fn pixel(&self, (u, v): (f32, f32)) -> (u16, u16) {
        let (w, h) = self.canvas;
        let x = (u * w as f32).clamp(0.0, (w.max(1) - 1) as f32);
        let y = (v * h as f32).clamp(0.0, (h.max(1) - 1) as f32);
        (x as u16, y as u16)
    }
}

/// One controller's state this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hand {
    /// None when the controller is not tracked.
    pub ray: Option<Ray>,
    /// Trigger: left button.
    pub select: bool,
    /// How far the trigger is pulled, 0..1 (a controller with a click-only button gives 0 or 1).
    pub select_value: f32,
    /// Second button (B or Y): right button.
    pub secondary: bool,
    /// Thumbstick up/down, -1..1 (up is positive).
    pub scroll: f32,
}

/// A pointer event for the Mac: Apple button mask and canvas pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerEvent {
    pub buttons: u8,
    pub x: u16,
    pub y: u16,
}

/// One Euro filter settings (Casiez et al., CHI 2012): strong smoothing when the hand is still, little when it
/// moves fast.
#[derive(Clone, Copy, Debug)]
pub struct OneEuroConfig {
    /// Cutoff frequency at rest, Hz. Lower: steadier, but more lag on slow moves.
    pub min_cutoff_hz: f32,
    /// How much the cutoff grows with speed, per m/s on the screen. Higher: less lag on fast moves.
    pub beta: f32,
    /// Cutoff for the speed estimate, Hz.
    pub d_cutoff_hz: f32,
}

/// Tuning.
#[derive(Clone, Copy, Debug)]
pub struct PointerConfig {
    /// Thumbstick dead zone.
    pub dead_zone: f32,
    /// Wheel clicks per second at full stick.
    pub scroll_clicks_per_s: f32,
    /// Filter for the hit point; None uses the raw hit point.
    pub filter: Option<OneEuroConfig>,
    /// Trigger value (0..1) at which the pointer freezes, before the click: the hand moves while the finger pulls
    /// the trigger. Above 1: freeze only at the press.
    pub freeze_at: f32,
    /// A freeze puts the pointer where it was this long ago (before the hand started to move with the finger).
    pub lookback_s: f32,
    /// A frozen pointer follows the ray again when the ray is this far from the frozen point, in metres on the
    /// screen. With a button held this starts a drag.
    pub unfreeze_m: f32,
    /// After a release the pointer stays frozen this long, so a second click lands on the same point.
    pub hold_after_release_s: f32,
}

impl Default for PointerConfig {
    fn default() -> Self {
        // Unverified starting values: tune them in the headset (docs/m3-research.md).
        Self {
            dead_zone: 0.2,
            scroll_clicks_per_s: 20.0,
            filter: Some(OneEuroConfig { min_cutoff_hz: 1.0, beta: 4.0, d_cutoff_hz: 1.0 }),
            freeze_at: 0.15,
            lookback_s: 0.1,
            unfreeze_m: 0.03,
            hold_after_release_s: 0.3,
        }
    }
}

impl PointerConfig {
    /// No filter and no freezing: events go exactly where the ray points (for tests and debugging).
    pub fn raw() -> Self {
        Self { filter: None, freeze_at: 2.0, lookback_s: 0.0, unfreeze_m: 0.0, hold_after_release_s: 0.0,
            ..Default::default() }
    }
}

/// One Euro filter state for a 2D point (metres on the screen).
#[derive(Clone, Copy, Debug)]
struct OneEuro {
    pos: (f32, f32),
    speed: f32,
}

impl OneEuro {
    fn alpha(cutoff_hz: f32, dt: f32) -> f32 {
        let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff_hz.max(1e-3));
        1.0 / (1.0 + tau / dt)
    }

    fn step(state: &mut Option<Self>, cfg: &OneEuroConfig, x: (f32, f32), dt: f32) -> (f32, f32) {
        let Some(s) = state.as_mut() else {
            *state = Some(Self { pos: x, speed: 0.0 });
            return x;
        };
        if dt <= 0.0 {
            return s.pos;
        }
        let raw_speed = ((x.0 - s.pos.0).powi(2) + (x.1 - s.pos.1).powi(2)).sqrt() / dt;
        let ad = Self::alpha(cfg.d_cutoff_hz, dt);
        s.speed += ad * (raw_speed - s.speed);
        let a = Self::alpha(cfg.min_cutoff_hz + cfg.beta * s.speed, dt);
        s.pos = (s.pos.0 + a * (x.0 - s.pos.0), s.pos.1 + a * (x.1 - s.pos.1));
        s.pos
    }
}

/// How long the position history is kept, seconds.
const HISTORY_S: f32 = 0.5;

/// Keeps the pointer state between frames and makes the events to send.
#[derive(Debug, Default)]
pub struct Pointer {
    cfg: PointerConfig,
    /// Last sent position.
    pos: Option<(u16, u16)>,
    buttons: u8,
    scroll_accum: f32,
    /// Seconds since start (sum of `dt`).
    time: f32,
    filter: Option<OneEuro>,
    /// Filtered hit points (time, (u, v)), newest last.
    history: std::collections::VecDeque<(f32, (f32, f32))>,
    /// The pointer is held at this (u, v).
    frozen: Option<(f32, f32)>,
    /// After a release: the freeze ends at this time.
    frozen_until: Option<f32>,
    /// Last position the controller itself sent.
    own: Option<(u16, u16)>,
    /// Something else (the mouse) moved the pointer: the controller takes it back only when it moves.
    yielded: bool,
}

/// After the mouse moved the pointer, the controller takes it back when its own aim moves this many pixels.
const TAKE_BACK_PX: i32 = 12;

impl Pointer {
    pub fn new(cfg: PointerConfig) -> Self {
        Self { cfg, ..Default::default() }
    }

    /// Where the pointer is (for drawing the cursor), if it was ever on the screen.
    pub fn position(&self) -> Option<(u16, u16)> {
        self.pos
    }

    /// The filtered point `lookback_s` ago (the oldest one if the history is shorter), else `now`.
    fn looked_back(&self, now: (f32, f32)) -> (f32, f32) {
        let t = self.time - self.cfg.lookback_s;
        self.history.iter().rev().find(|(at, _)| *at <= t).or(self.history.front()).map_or(now, |(_, p)| *p)
    }

    /// Advances one frame (`dt` seconds) and returns the events to send, in order.
    pub fn update(&mut self, screen: &Screen, hand: &Hand, dt: f32) -> Vec<PointerEvent> {
        let mut out = Vec::new();
        self.time += dt.max(0.0);
        let hit = hand.ray.as_ref().and_then(|r| screen.hit(r));
        let (w, h) = (screen.width_m, screen.height_m);
        let filtered = match hit {
            Some((u, v)) => {
                let p = match &self.cfg.filter {
                    Some(f) => {
                        let m = OneEuro::step(&mut self.filter, f, (u * w, v * h), dt);
                        (m.0 / w, m.1 / h)
                    }
                    None => (u, v),
                };
                self.history.push_back((self.time, p));
                while self.history.front().is_some_and(|(t, _)| *t < self.time - HISTORY_S) {
                    self.history.pop_front();
                }
                Some(p)
            }
            None => {
                // Off the screen: start the filter again when the ray comes back.
                self.filter = None;
                self.history.clear();
                None
            }
        };

        let held = self.buttons != 0;
        let pulling = hand.select_value >= self.cfg.freeze_at;
        if self.frozen_until.is_some_and(|t| self.time >= t) {
            self.frozen = None;
            self.frozen_until = None;
        }
        // The finger starts to pull the trigger: hold the pointer where it was just before.
        if !held && pulling && self.frozen.is_none()
            && let Some(f) = filtered
        {
            self.frozen = Some(self.looked_back(f));
        }
        // The ray moved far from the frozen point: follow it again (a drag, if a button is held).
        if let (Some(fz), Some(f)) = (self.frozen, filtered)
            && ((f.0 - fz.0) * w).hypot((f.1 - fz.1) * h) > self.cfg.unfreeze_m
        {
            self.frozen = None;
            self.frozen_until = None;
        }
        if !pulling && !held && self.frozen_until.is_none() {
            self.frozen = None;
        }

        // Buttons are pressed only while on the screen; released anywhere (so a drag can end off the screen).
        let want = if hit.is_some() || held {
            (if hand.select { BTN_LEFT } else { 0 }) | (if hand.secondary { BTN_RIGHT } else { 0 })
        } else {
            0
        };
        if want & !self.buttons != 0 && self.frozen.is_none()
            && let Some(f) = filtered
        {
            // A press without an earlier freeze (click-only button, or the right button).
            self.frozen = Some(self.looked_back(f));
        }
        if held && want == 0 && self.frozen.is_some() {
            self.frozen_until = Some(self.time + self.cfg.hold_after_release_s);
        }

        let new_pos = match (self.frozen, filtered) {
            (Some(fz), _) => Some(screen.pixel(fz)),
            (None, Some(f)) => Some(screen.pixel(f)),
            (None, None) => self.pos,
        };
        if let Some(p) = new_pos {
            // While the mouse owns the pointer, a still controller sends no moves (it can still scroll).
            let keep_yielding = self.yielded && want == self.buttons
                && self.own.is_some_and(|o| (o.0 as i32 - p.0 as i32).abs().max((o.1 as i32 - p.1 as i32).abs())
                    <= TAKE_BACK_PX);
            if !keep_yielding && (new_pos != self.own || want != self.buttons || self.yielded) {
                self.yielded = false;
                self.buttons = want;
                self.pos = Some(p);
                self.own = Some(p);
                out.push(PointerEvent { buttons: want, x: p.0, y: p.1 });
            }
            // Scroll: only while on the screen.
            if hit.is_some() && hand.scroll.abs() > self.cfg.dead_zone {
                let mag = (hand.scroll.abs() - self.cfg.dead_zone) / (1.0 - self.cfg.dead_zone);
                self.scroll_accum += hand.scroll.signum() * mag * self.cfg.scroll_clicks_per_s * dt;
            } else {
                self.scroll_accum = 0.0;
            }
            let clicks = self.scroll_accum.trunc();
            self.scroll_accum -= clicks;
            let bit = if clicks > 0.0 { BTN_SCROLL_UP } else { BTN_SCROLL_DOWN };
            let p = self.pos.unwrap_or(p);
            for _ in 0..clicks.abs() as u32 {
                out.push(PointerEvent { buttons: self.buttons | bit, x: p.0, y: p.1 });
                out.push(PointerEvent { buttons: self.buttons, x: p.0, y: p.1 });
            }
        }
        out
    }
}

/// A mouse (relative motion) moving the same pointer as the controller: whichever moved last owns the position.
/// Buttons of the mouse and the controller are merged, so neither releases the other's button.
#[derive(Debug, Default)]
pub struct Mouse {
    /// Position in canvas pixels (fractions kept between reports).
    pos: Option<(f32, f32)>,
    buttons: u8,
}

impl Mouse {
    /// Mouse buttons held now.
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// The pointer moved by something else (the controller): continue from there.
    pub fn follow(&mut self, (x, y): (u16, u16)) {
        self.pos = Some((x as f32, y as f32));
    }

    fn at(&mut self, canvas: (u32, u32)) -> (f32, f32) {
        *self.pos.get_or_insert((canvas.0 as f32 / 2.0, canvas.1 as f32 / 2.0))
    }

    fn event(&self, other_buttons: u8) -> PointerEvent {
        let (x, y) = self.pos.unwrap_or_default();
        PointerEvent { buttons: self.buttons | other_buttons, x: x as u16, y: y as u16 }
    }

    /// Relative motion: `speed` canvas pixels per mouse count. None if the pixel did not change.
    pub fn motion(&mut self, canvas: (u32, u32), dx: i32, dy: i32, speed: f32, other_buttons: u8)
        -> Option<PointerEvent> {
        let (x, y) = self.at(canvas);
        let max = |n: u32| (n.max(1) - 1) as f32;
        let new = ((x + dx as f32 * speed).clamp(0.0, max(canvas.0)), (y + dy as f32 * speed).clamp(0.0, max(canvas.1)));
        let moved = (new.0 as u16, new.1 as u16) != (x as u16, y as u16);
        self.pos = Some(new);
        moved.then(|| self.event(other_buttons))
    }

    /// A button (Apple bit) went down or up.
    pub fn button(&mut self, canvas: (u32, u32), bit: u8, down: bool, other_buttons: u8) -> Option<PointerEvent> {
        self.at(canvas);
        let before = self.buttons;
        if down { self.buttons |= bit } else { self.buttons &= !bit }
        (self.buttons != before).then(|| self.event(other_buttons))
    }

    /// Wheel notches (positive is up): one press and release with the scroll bit per notch.
    pub fn wheel(&mut self, canvas: (u32, u32), notches: i32, other_buttons: u8) -> Vec<PointerEvent> {
        self.at(canvas);
        let base = self.event(other_buttons);
        let bit = if notches > 0 { BTN_SCROLL_UP } else { BTN_SCROLL_DOWN };
        (0..notches.unsigned_abs()).flat_map(|_| [PointerEvent { buttons: base.buttons | bit, ..base }, base])
            .collect()
    }

    /// Releases the mouse buttons (the mouse went away, or input stopped going to the Mac).
    pub fn release(&mut self, other_buttons: u8) -> Option<PointerEvent> {
        (self.buttons != 0 && self.pos.is_some()).then(|| {
            self.buttons = 0;
            self.event(other_buttons)
        })
    }
}

impl Pointer {
    /// Controller buttons held now.
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// The pointer moved by something else (the mouse): the controller's next event starts from its own aim.
    pub fn follow(&mut self, pos: (u16, u16)) {
        self.pos = Some(pos);
        self.yielded = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Screen {
        Screen { center: Vec3 { x: 0.0, y: 0.0, z: -1.5 }, width_m: 1.6, height_m: 0.9, canvas: (3840, 2160) }
    }

    fn at(x: f32, y: f32) -> Ray {
        Ray { position: Vec3 { x, y, z: 0.0 }, orientation: Quat::IDENTITY }
    }

    /// Rotation of `deg` degrees about the Y axis (positive turns -Z toward -X, i.e. to the left).
    fn yaw(deg: f32) -> Quat {
        let h = deg.to_radians() / 2.0;
        Quat { x: 0.0, y: h.sin(), z: 0.0, w: h.cos() }
    }

    #[test]
    fn straight_ahead_hits_the_centre() {
        let s = screen();
        assert_eq!(s.hit(&at(0.0, 0.0)), Some((0.5, 0.5)));
        assert_eq!(s.pixel((0.5, 0.5)), (1920, 1080));
    }

    #[test]
    fn corners_and_misses() {
        let s = screen();
        let (u, v) = s.hit(&at(-0.79, 0.44)).unwrap(); // near the top left
        assert!(u < 0.01 && v < 0.02, "{u} {v}");
        assert_eq!(s.hit(&at(0.81, 0.0)), None); // right of the screen
        let away = Ray { position: Vec3::default(), orientation: yaw(180.0) };
        assert_eq!(s.hit(&away), None); // pointing backwards
    }

    #[test]
    fn rotation_moves_the_hit() {
        let s = screen();
        // 10 degrees to the left at 1.5 m: x = -1.5 * tan(10 deg) = -0.2645 m -> u = 0.5 - 0.2645 / 1.6
        let (u, v) = s.hit(&Ray { position: Vec3::default(), orientation: yaw(10.0) }).unwrap();
        assert!((u - (0.5 - 0.2645 / 1.6)).abs() < 1e-3, "{u}");
        assert!((v - 0.5).abs() < 1e-5);
    }

    #[test]
    fn click_sends_press_and_release_at_the_aim_point() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::raw());
        let hand = |select| Hand { ray: Some(at(0.0, 0.0)), select, ..Default::default() };
        assert_eq!(p.update(&s, &hand(false), 0.016), vec![PointerEvent { buttons: 0, x: 1920, y: 1080 }]);
        assert_eq!(p.update(&s, &hand(false), 0.016), vec![]); // nothing changed
        assert_eq!(p.update(&s, &hand(true), 0.016), vec![PointerEvent { buttons: BTN_LEFT, x: 1920, y: 1080 }]);
        assert_eq!(p.update(&s, &hand(false), 0.016), vec![PointerEvent { buttons: 0, x: 1920, y: 1080 }]);
    }

    #[test]
    fn release_off_screen_ends_a_drag() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::raw());
        p.update(&s, &Hand { ray: Some(at(0.0, 0.0)), select: true, ..Default::default() }, 0.016);
        let off = Hand { ray: Some(at(5.0, 0.0)), select: false, ..Default::default() };
        assert_eq!(p.update(&s, &off, 0.016), vec![PointerEvent { buttons: 0, x: 1920, y: 1080 }]);
    }

    #[test]
    fn no_press_while_off_screen() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::default());
        assert_eq!(p.update(&s, &Hand { ray: Some(at(5.0, 0.0)), select: true, ..Default::default() }, 0.016), vec![]);
    }

    #[test]
    fn stick_scrolls_in_wheel_clicks() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::raw());
        let up = Hand { ray: Some(at(0.0, 0.0)), scroll: 1.0, ..Default::default() };
        let mut ev = p.update(&s, &up, 0.0); // first: only the move
        assert_eq!(ev.len(), 1);
        ev = p.update(&s, &up, 0.1); // 20 clicks/s * 0.1 s = 2 clicks
        assert_eq!(ev, vec![
            PointerEvent { buttons: BTN_SCROLL_UP, x: 1920, y: 1080 },
            PointerEvent { buttons: 0, x: 1920, y: 1080 },
            PointerEvent { buttons: BTN_SCROLL_UP, x: 1920, y: 1080 },
            PointerEvent { buttons: 0, x: 1920, y: 1080 },
        ]);
        let down = Hand { scroll: -1.0, ..up };
        assert!(p.update(&s, &down, 0.05).iter().any(|e| e.buttons == BTN_SCROLL_DOWN));
        let still = Hand { scroll: 0.1, ..up }; // inside the dead zone
        assert_eq!(p.update(&s, &still, 1.0), vec![]);
    }

    #[test]
    fn secondary_is_right_button() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::raw());
        p.update(&s, &Hand { ray: Some(at(0.0, 0.0)), ..Default::default() }, 0.016);
        let ev = p.update(&s, &Hand { ray: Some(at(0.0, 0.0)), secondary: true, ..Default::default() }, 0.016);
        assert_eq!(ev, vec![PointerEvent { buttons: BTN_RIGHT, x: 1920, y: 1080 }]);
    }

    /// 72 Hz, like the Frame.
    const DT: f32 = 1.0 / 72.0;

    fn aim(x: f32, value: f32) -> Hand {
        Hand { ray: Some(at(x, 0.0)), select: value >= 0.9, select_value: value, ..Default::default() }
    }

    #[test]
    fn pulling_the_trigger_freezes_the_pointer_before_the_press() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig { filter: None, ..Default::default() });
        for _ in 0..20 {
            p.update(&s, &aim(0.0, 0.0), DT);
        }
        // The finger pulls the trigger and the hand moves 1 cm to the right as it does.
        let mut events = Vec::new();
        for (k, value) in [0.2, 0.4, 0.6, 0.8, 1.0].into_iter().enumerate() {
            events.extend(p.update(&s, &aim(0.002 * (k + 1) as f32, value), DT));
        }
        assert_eq!(events, vec![PointerEvent { buttons: BTN_LEFT, x: 1920, y: 1080 }], "press at the first point");
        // Release, with the hand moving back a little: the release lands at the same point too.
        let release = p.update(&s, &aim(0.012, 0.0), DT);
        assert_eq!(release, vec![PointerEvent { buttons: 0, x: 1920, y: 1080 }]);
    }

    #[test]
    fn click_only_button_uses_the_point_from_before_the_press() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig { filter: None, ..Default::default() });
        for _ in 0..20 {
            p.update(&s, &aim(0.0, 0.0), DT);
        }
        // The press frame itself already moved 1 cm: the lookback puts the press where the pointer was.
        let ev = p.update(&s, &aim(0.01, 1.0), DT);
        assert_eq!(ev, vec![PointerEvent { buttons: BTN_LEFT, x: 1920, y: 1080 }]);
    }

    #[test]
    fn moving_far_while_held_is_a_drag() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig { filter: None, ..Default::default() });
        for _ in 0..20 {
            p.update(&s, &aim(0.0, 0.0), DT);
        }
        p.update(&s, &aim(0.0, 1.0), DT);
        assert_eq!(p.update(&s, &aim(0.02, 1.0), DT), vec![], "2 cm: still frozen");
        let ev = p.update(&s, &aim(0.1, 1.0), DT);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].buttons, BTN_LEFT, "drag keeps the button down");
        assert!(ev[0].x > 1920 + 200, "follows the ray: {:?}", ev[0]);
    }

    #[test]
    fn second_click_soon_after_lands_on_the_same_point() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig { filter: None, ..Default::default() });
        for _ in 0..20 {
            p.update(&s, &aim(0.0, 0.0), DT);
        }
        let mut ev = Vec::new();
        for (x, v) in [(0.0, 1.0), (0.004, 0.0), (0.008, 0.0), (0.01, 1.0), (0.012, 0.0)] {
            ev.extend(p.update(&s, &aim(x, v), DT));
        }
        assert!(ev.iter().all(|e| (e.x, e.y) == (1920, 1080)), "{ev:?}");
        assert_eq!(ev.iter().filter(|e| e.buttons == BTN_LEFT).count(), 2);
        // Later the pointer follows the ray again.
        let mut last = Vec::new();
        for _ in 0..40 {
            last = p.update(&s, &aim(0.012, 0.0), DT);
            if !last.is_empty() {
                break;
            }
        }
        assert!(last.first().is_some_and(|e| e.x > 1920), "{last:?}");
    }

    #[test]
    fn filter_removes_hand_tremor() {
        let s = screen();
        let distinct = |cfg: PointerConfig| {
            let mut p = Pointer::new(cfg);
            let mut seen = std::collections::HashSet::new();
            for k in 0..144 {
                // +-0.5 mm tremor (1 px is 0.42 mm here) around a point half a pixel from a pixel edge.
                let x = 0.0002 + if k % 2 == 0 { 0.0005 } else { -0.0005 };
                p.update(&s, &aim(x, 0.0), DT);
                if k > 36 {
                    seen.insert(p.position());
                }
            }
            seen.len()
        };
        let raw = distinct(PointerConfig::raw());
        let filtered = distinct(PointerConfig::default());
        assert!(raw >= 2, "raw follows the tremor: {raw}");
        assert_eq!(filtered, 1, "filtered pointer stays still");
    }

    #[test]
    fn filter_follows_a_fast_move_quickly() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::default());
        for _ in 0..36 {
            p.update(&s, &aim(0.0, 0.0), DT);
        }
        // Move 40 cm in 0.25 s, then stop: within 0.25 s more the pointer is within 1 cm of the target.
        for k in 1..=18 {
            p.update(&s, &aim(0.4 * k as f32 / 18.0, 0.0), DT);
        }
        for _ in 0..18 {
            p.update(&s, &aim(0.4, 0.0), DT);
        }
        let x_m = (p.position().unwrap().0 as f32 / 3840.0 - 0.5) * 1.6;
        assert!((x_m - 0.4).abs() < 0.01, "pointer at {x_m} m");
    }

    #[test]
    fn mouse_moves_and_clamps_and_merges_buttons() {
        let canvas = (3840, 2160);
        let mut m = Mouse::default();
        assert_eq!(m.motion(canvas, 10, -5, 2.0, 0), Some(PointerEvent { buttons: 0, x: 1940, y: 1070 }));
        assert_eq!(m.motion(canvas, 0, 0, 2.0, 0), None);
        assert_eq!(m.motion(canvas, -100_000, 100_000, 2.0, 0), Some(PointerEvent { buttons: 0, x: 0, y: 2159 }));
        // The controller holds the left button: a mouse right click keeps it down.
        assert_eq!(m.button(canvas, BTN_RIGHT, true, BTN_LEFT), Some(PointerEvent { buttons: 3, x: 0, y: 2159 }));
        assert_eq!(m.button(canvas, BTN_RIGHT, true, BTN_LEFT), None, "already down");
        assert_eq!(m.release(0), Some(PointerEvent { buttons: 0, x: 0, y: 2159 }));
        assert_eq!(m.release(0), None);
    }

    #[test]
    fn mouse_continues_from_the_controller_and_scrolls() {
        let canvas = (3840, 2160);
        let mut m = Mouse::default();
        m.follow((100, 200));
        assert_eq!(m.motion(canvas, 1, 0, 1.5, 0), Some(PointerEvent { buttons: 0, x: 101, y: 200 }));
        let ev = m.wheel(canvas, -2, 0);
        assert_eq!(ev.len(), 4);
        assert_eq!(ev[0].buttons, BTN_SCROLL_DOWN);
        assert_eq!(ev[1].buttons, 0);
    }

    #[test]
    fn still_controller_does_not_take_the_pointer_from_the_mouse() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig::raw());
        p.update(&s, &aim(0.0, 0.0), DT);
        p.follow((100, 100)); // the mouse moved the pointer away
        assert_eq!(p.update(&s, &aim(0.0, 0.0), DT), vec![], "same aim: nothing");
        assert_eq!(p.update(&s, &aim(0.002, 0.0), DT), vec![], "a few pixels: still nothing");
        let ev = p.update(&s, &aim(0.05, 0.0), DT);
        assert_eq!(ev.len(), 1, "moved 5 cm: the controller takes the pointer back");
        assert!(ev[0].x > 1920);
    }
}
