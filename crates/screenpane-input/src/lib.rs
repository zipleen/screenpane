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

/// Tuning.
#[derive(Clone, Copy, Debug)]
pub struct PointerConfig {
    /// Thumbstick dead zone.
    pub dead_zone: f32,
    /// Wheel clicks per second at full stick.
    pub scroll_clicks_per_s: f32,
    /// 0 = no smoothing, closer to 1 = more (exponential moving average of the hit point).
    pub smoothing: f32,
}

impl Default for PointerConfig {
    fn default() -> Self {
        Self { dead_zone: 0.2, scroll_clicks_per_s: 20.0, smoothing: 0.5 }
    }
}

/// Keeps the pointer state between frames and makes the events to send.
#[derive(Debug, Default)]
pub struct Pointer {
    cfg: PointerConfig,
    /// Last sent position.
    pos: Option<(u16, u16)>,
    /// Smoothed hit point (u, v).
    smooth: Option<(f32, f32)>,
    buttons: u8,
    scroll_accum: f32,
}

impl Pointer {
    pub fn new(cfg: PointerConfig) -> Self {
        Self { cfg, ..Default::default() }
    }

    /// Where the pointer is (for drawing the cursor), if it was ever on the screen.
    pub fn position(&self) -> Option<(u16, u16)> {
        self.pos
    }

    /// Advances one frame (`dt` seconds) and returns the events to send, in order.
    pub fn update(&mut self, screen: &Screen, hand: &Hand, dt: f32) -> Vec<PointerEvent> {
        let mut out = Vec::new();
        let hit = hand.ray.as_ref().and_then(|r| screen.hit(r));
        if let Some(h) = hit {
            let a = self.cfg.smoothing.clamp(0.0, 0.95);
            let s = match self.smooth {
                // Do not smooth while a button goes down or up: clicks must land where the user aims now.
                Some(prev) if a > 0.0 => (prev.0 * a + h.0 * (1.0 - a), prev.1 * a + h.1 * (1.0 - a)),
                _ => h,
            };
            self.smooth = Some(s);
        }
        // Buttons are pressed only while on the screen; released anywhere (so a drag can end off the screen).
        let want = if hit.is_some() || self.buttons != 0 {
            (if hand.select { BTN_LEFT } else { 0 }) | (if hand.secondary { BTN_RIGHT } else { 0 })
        } else {
            0
        };
        let new_pos = match (hit, self.smooth) {
            (Some(_), Some(s)) => Some(screen.pixel(s)),
            _ => self.pos,
        };
        if let Some(p) = new_pos {
            let pressed_now = want & !self.buttons;
            if new_pos != self.pos || want != self.buttons {
                // A new press goes at the current (unsmoothed) point.
                let p = match (pressed_now != 0, hit) {
                    (true, Some(h)) => {
                        self.smooth = Some(h);
                        screen.pixel(h)
                    }
                    _ => p,
                };
                self.buttons = want;
                self.pos = Some(p);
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
        let mut p = Pointer::new(PointerConfig { smoothing: 0.0, ..Default::default() });
        let hand = |select| Hand { ray: Some(at(0.0, 0.0)), select, ..Default::default() };
        assert_eq!(p.update(&s, &hand(false), 0.016), vec![PointerEvent { buttons: 0, x: 1920, y: 1080 }]);
        assert_eq!(p.update(&s, &hand(false), 0.016), vec![]); // nothing changed
        assert_eq!(p.update(&s, &hand(true), 0.016), vec![PointerEvent { buttons: BTN_LEFT, x: 1920, y: 1080 }]);
        assert_eq!(p.update(&s, &hand(false), 0.016), vec![PointerEvent { buttons: 0, x: 1920, y: 1080 }]);
    }

    #[test]
    fn release_off_screen_ends_a_drag() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig { smoothing: 0.0, ..Default::default() });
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
        let mut p = Pointer::new(PointerConfig { smoothing: 0.0, ..Default::default() });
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
        let mut p = Pointer::new(PointerConfig { smoothing: 0.0, ..Default::default() });
        p.update(&s, &Hand { ray: Some(at(0.0, 0.0)), ..Default::default() }, 0.016);
        let ev = p.update(&s, &Hand { ray: Some(at(0.0, 0.0)), secondary: true, ..Default::default() }, 0.016);
        assert_eq!(ev, vec![PointerEvent { buttons: BTN_RIGHT, x: 1920, y: 1080 }]);
    }
}
