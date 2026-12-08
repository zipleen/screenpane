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

/// Rotates `v` about +Y by `yaw` radians (positive turns -Z toward -X, to the left).
pub fn rotate_y(v: Vec3, yaw: f32) -> Vec3 {
    let (s, c) = yaw.sin_cos();
    Vec3 { x: v.x * c + v.z * s, y: v.y, z: -v.x * s + v.z * c }
}

/// Rotates `v` about +X by `a` radians (right-handed: +Z turns toward +Y when `a` is negative).
pub fn rotate_x(v: Vec3, a: f32) -> Vec3 {
    let (s, c) = a.sin_cos();
    Vec3 { x: v.x, y: v.y * c - v.z * s, z: v.y * s + v.z * c }
}

/// One flat panel: a rectangle centred at `center`, turned by `yaw` about +Y (yaw 0 faces +Z, toward a user at
/// the origin looking down -Z). It shows the canvas columns `u_range` (fractions, 0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub center: Vec3,
    pub yaw: f32,
    /// How far the top edge leans back (radians; 0 stands upright, 30 degrees is a keyboard on a desk). Turned
    /// about the panel's own X axis, then by `yaw`.
    pub pitch: f32,
    pub width_m: f32,
    pub height_m: f32,
    /// The part of the canvas this panel shows (0..1 across, 0..1 down). Two displays of different sizes leave
    /// part of the canvas below the lower one unused.
    pub u_range: (f32, f32),
    pub v_range: (f32, f32),
    /// None: flat. Some: a piece of a vertical cylinder with this radius (metres). The middle of the screen is at
    /// `center`, the axis is `radius` in front of it (toward the viewer), so the left and right edges come toward
    /// the viewer. `width_m` is the length along the arc. `pitch` is not used for a curved screen.
    pub curve_radius_m: Option<f32>,
}

impl Screen {
    /// The radius used for a curved screen: never so small that the arc is more than 180 degrees.
    pub fn radius(&self) -> Option<f32> {
        let r = self.curve_radius_m.filter(|r| r.is_finite() && *r > 0.0)?;
        Some(r.max(self.width_m / std::f32::consts::PI))
    }

    /// The yaw of the surface at the panel's own `u` (0..1): the cursor lies on the curve. Flat: `yaw`.
    pub fn yaw_at(&self, u: f32) -> f32 {
        match self.radius() {
            Some(r) => self.yaw - (u - 0.5) * self.width_m / r,
            None => self.yaw,
        }
    }

    /// The panel's orientation: leaned back by `pitch`, then turned by `yaw` about +Y.
    pub fn orientation(&self) -> Quat {
        let (sy, cy) = (self.yaw / 2.0).sin_cos();
        let (sx, cx) = (-self.pitch / 2.0).sin_cos();
        // q = q_yaw * q_pitch
        Quat { x: cy * sx, y: sy * cx, z: -sy * sx, w: cy * cx }
    }

    /// Where the ray hits this panel: the point (in space) and the panel's own (u, v) in 0..1 (v grows down).
    pub fn hit_local(&self, ray: &Ray) -> Option<(Vec3, (f32, f32))> {
        if let Some(r) = self.radius() {
            return self.hit_curved(ray, r);
        }
        let to_local = |v: Vec3| rotate_x(rotate_y(v, -self.yaw), self.pitch);
        let d = to_local(ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 }));
        let o = to_local(Vec3 { x: ray.position.x - self.center.x, y: ray.position.y - self.center.y,
            z: ray.position.z - self.center.z });
        if d.z >= -1e-6 {
            return None; // parallel to the panel or pointing away from it
        }
        let t = -o.z / d.z;
        if t <= 0.0 {
            return None; // the panel is behind the controller
        }
        let (px, py) = (o.x + d.x * t, o.y + d.y * t);
        let u = px / self.width_m + 0.5;
        let v = 0.5 - py / self.height_m;
        if !((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)) {
            return None;
        }
        let dw = ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
        let p = Vec3 { x: ray.position.x + dw.x * t, y: ray.position.y + dw.y * t, z: ray.position.z + dw.z * t };
        Some((p, (u, v)))
    }

    /// `hit_local` for a curved screen: the ray against the inside of the cylinder.
    fn hit_curved(&self, ray: &Ray, r: f32) -> Option<(Vec3, (f32, f32))> {
        let to_local = |v: Vec3| rotate_y(v, -self.yaw);
        let dw = ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
        let d = to_local(dw);
        let o = to_local(Vec3 { x: ray.position.x - self.center.x, y: ray.position.y - self.center.y,
            z: ray.position.z - self.center.z });
        // The axis is at local (0, _, r). Solve |(o.x + t d.x, o.z - r + t d.z)| = r for t.
        let a = d.x * d.x + d.z * d.z;
        if a < 1e-9 {
            return None; // straight up or down
        }
        let oz = o.z - r;
        let b = 2.0 * (o.x * d.x + oz * d.z);
        let c = o.x * o.x + oz * oz - r * r;
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let t = (-b + disc.sqrt()) / (2.0 * a); // the far wall: the inside of the cylinder
        if t <= 0.0 {
            return None;
        }
        let (px, py, pz) = (o.x + d.x * t, o.y + d.y * t, o.z + d.z * t);
        let theta = px.atan2(r - pz);
        let u = theta * r / self.width_m + 0.5;
        let v = 0.5 - py / self.height_m;
        if !((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)) {
            return None;
        }
        let p = Vec3 { x: ray.position.x + dw.x * t, y: ray.position.y + dw.y * t, z: ray.position.z + dw.z * t };
        Some((p, (u, v)))
    }

    /// The point in space for this panel's own (u, v), lifted `lift_m` toward the user.
    pub fn point(&self, (u, v): (f32, f32), lift_m: f32) -> Vec3 {
        if let Some(r) = self.radius() {
            let theta = (u - 0.5) * self.width_m / r;
            let (s, c) = theta.sin_cos();
            // The lift goes along the surface normal, toward the axis.
            let local = rotate_y(Vec3 { x: r * s - lift_m * s, y: (0.5 - v) * self.height_m,
                z: r - r * c + lift_m * c }, self.yaw);
            return Vec3 { x: self.center.x + local.x, y: self.center.y + local.y, z: self.center.z + local.z };
        }
        let local = rotate_y(rotate_x(Vec3 { x: (u - 0.5) * self.width_m, y: (0.5 - v) * self.height_m, z: lift_m },
            -self.pitch), self.yaw);
        Vec3 { x: self.center.x + local.x, y: self.center.y + local.y, z: self.center.z + local.z }
    }
}

/// The canvas shown on one or more panels.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub panels: Vec<Screen>,
    /// Canvas size in pixels.
    pub canvas: (u32, u32),
}

impl Surface {
    /// The whole canvas on one panel facing +Z, centred at `center`.
    pub fn single(center: Vec3, width_m: f32, height_m: f32, canvas: (u32, u32)) -> Self {
        Self { panels: vec![Screen { center, yaw: 0.0, pitch: 0.0, width_m, height_m, u_range: (0.0, 1.0),
            v_range: (0.0, 1.0), curve_radius_m: None }],
            canvas }
    }

    /// Where the ray hits: point in space, panel index and canvas (u, v).
    pub fn hit_point(&self, ray: &Ray) -> Option<(Vec3, usize, (f32, f32))> {
        self.panels.iter().enumerate().find_map(|(i, p)| {
            let (pt, (u, v)) = p.hit_local(ray)?;
            Some((pt, i, (p.u_range.0 + u * (p.u_range.1 - p.u_range.0), p.v_range.0 + v * (p.v_range.1 - p.v_range.0))))
        })
    }

    /// Canvas (u, v) where the ray hits, or None.
    pub fn hit(&self, ray: &Ray) -> Option<(f32, f32)> {
        self.hit_point(ray).map(|(_, _, uv)| uv)
    }

    /// Size of the whole canvas in metres (panel widths added up), for distances on the canvas.
    pub fn size_m(&self) -> (f32, f32) {
        (self.panels.iter().map(|p| p.width_m).sum::<f32>().max(1e-3),
            self.panels.first().map_or(1.0, |p| p.height_m))
    }

    /// The panel and point in space for canvas (u, v): where to draw the cursor.
    pub fn locate(&self, (u, v): (f32, f32), lift_m: f32) -> Option<(usize, Vec3)> {
        let (i, p) = self.panels.iter().enumerate()
            .find(|(_, p)| u >= p.u_range.0 && u <= p.u_range.1 && v >= p.v_range.0 && v <= p.v_range.1)?;
        let lu = (u - p.u_range.0) / (p.u_range.1 - p.u_range.0).max(1e-6);
        let lv = (v - p.v_range.0) / (p.v_range.1 - p.v_range.0).max(1e-6);
        Some((i, p.point((lu, lv), lift_m)))
    }

    /// The yaw of panel `i`'s surface at canvas column `u` (for the cursor on a curved screen).
    pub fn yaw_at(&self, i: usize, u: f32) -> f32 {
        let Some(p) = self.panels.get(i) else { return 0.0 };
        p.yaw_at((u - p.u_range.0) / (p.u_range.1 - p.u_range.0).max(1e-6))
    }

    /// Canvas pixel for (u, v).
    pub fn pixel(&self, (u, v): (f32, f32)) -> (u16, u16) {
        let (w, h) = self.canvas;
        let x = (u * w as f32).clamp(0.0, (w.max(1) - 1) as f32);
        let y = (v * h as f32).clamp(0.0, (h.max(1) - 1) as f32);
        (x as u16, y as u16)
    }
}

/// Where the screens are: `panels` panels side by side on an arc around the origin (the start position), each
/// showing an equal part of the canvas, all facing the user.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Direction of the middle of the arc, radians about +Y (0: straight ahead, -Z).
    pub yaw: f32,
    /// Height of the panel centres, metres.
    pub height_m: f32,
    /// Distance from the origin to the panels, metres.
    pub distance_m: f32,
    /// Width of the whole canvas, metres (each panel gets its share).
    pub width_m: f32,
    pub panels: u32,
    /// Gap between panels, metres.
    pub gap_m: f32,
    /// None: the panels are on an arc around the user, each facing them, the arc's middle at `yaw`. Some:
    /// the first panel faces the user at `yaw`, and each next one is joined at the right edge of the one before,
    /// turned toward the user by this angle (degrees; 0 is flat, 90 a right angle). Curved screens turn at least as
    /// much as their curve, so the joint never bends away from the user.
    pub side_angle_deg: Option<f32>,
    /// How much the screens curve, 0.0 (flat) to 1.0 (a circle around the user): the radius is
    /// `distance_m / curve`.
    pub curve: f32,
}

impl Layout {
    /// Mac points per metre of screen width for dynamic resolution: 1920 points on the default 1.8 m screen.
    pub const POINTS_PER_M: f32 = 1920.0 / 1.8;

    /// Dynamic resolution: the virtual display size in backing pixels for this layout. The text keeps its size
    /// in metres, so a bigger screen shows more of the desktop. Each panel is 16:9. The caller fits it into the
    /// host's cap (pippin `DisplayRequest::for_pixels`).
    pub fn dynamic_pixels(&self, scale: f32) -> (u32, u32) {
        let n = self.panels.max(1) as f32;
        let w = self.width_m * Self::POINTS_PER_M * scale;
        let h = w / n * 9.0 / 16.0;
        let even = |v: f32| ((v / 2.0).round() as u32 * 2).max(2);
        (even(w), even(h))
    }

    pub const MIN_DISTANCE_M: f32 = 0.4;
    pub const MAX_DISTANCE_M: f32 = 6.0;
    pub const MIN_WIDTH_M: f32 = 0.3;
    pub const MAX_WIDTH_M: f32 = 8.0;
    pub const MAX_SIDE_ANGLE_DEG: f32 = 90.0;

    /// The cylinder radius of each screen, or None when flat.
    pub fn curve_radius(&self) -> Option<f32> {
        let c = if self.curve.is_finite() { self.curve.clamp(0.0, 1.0) } else { 0.0 };
        if c < 0.01 {
            return None;
        }
        let w = self.width_m / self.panels.max(1) as f32;
        Some((self.distance_m / c).max(w / std::f32::consts::PI))
    }

    /// The angle from the middle of a panel to its edge, seen from the origin, radians.
    fn half_angle(&self, w: f32) -> f32 {
        match self.curve_radius() {
            None => (w / 2.0 / self.distance_m).atan(),
            Some(r) => {
                // The edge is at (r sin p, r (1 - cos p)) from the middle, p = w / 2r; the viewer is `distance_m` away.
                let p = w / 2.0 / r;
                (r * p.sin()).atan2(self.distance_m - r * (1.0 - p.cos()))
            }
        }
    }

    /// The angle between two neighbour panels on the arc (no `side_angle_deg`), degrees.
    pub fn arc_angle_deg(&self) -> f32 {
        let w = self.width_m / self.panels.max(1) as f32;
        if self.curve_radius().is_some() {
            // Curved: the edges are `gap_m` apart along the curve.
            return (2.0 * self.half_angle(w) + self.gap_m / self.distance_m).to_degrees();
        }
        (2.0 * ((w + self.gap_m) / 2.0 / self.distance_m).atan()).to_degrees()
    }

    /// The angle from `yaw` to the outer edge of the leftmost panel, radians (positive is to the left).
    pub fn left_edge(&self) -> f32 {
        let n = self.panels.max(1) as f32;
        let w = self.width_m / n;
        let half = self.half_angle(w);
        match self.side_angle_deg {
            Some(_) => half,
            None => self.arc_angle_deg().to_radians() * (n - 1.0) / 2.0 + half,
        }
    }

    /// Centre and yaw of each panel, left to right.
    fn poses(&self, w: f32) -> Vec<(Vec3, f32)> {
        let n = self.panels.max(1);
        let ahead = |yaw: f32| rotate_y(Vec3 { x: 0.0, y: 0.0, z: -self.distance_m }, yaw);
        match self.side_angle_deg {
            None => {
                // Canvas left to right is the user's left to right: the first panel has the largest yaw (left).
                let step = self.arc_angle_deg().to_radians();
                (0..n).map(|i| {
                    let yaw = self.yaw + step * ((n - 1) as f32 / 2.0 - i as f32);
                    (ahead(yaw), yaw)
                }).collect()
            }
            Some(deg) => {
                let add = |c: Vec3, yaw: f32, x: f32, z: f32| {
                    let o = rotate_y(Vec3 { x, y: 0.0, z }, yaw);
                    Vec3 { x: c.x + o.x, y: c.y, z: c.z + o.z }
                };
                // A panel's right edge from its middle (sideways, toward the user) and the surface's turn there.
                let (ex, ez, turn) = match self.curve_radius() {
                    None => (w / 2.0, 0.0, 0.0),
                    Some(r) => {
                        let t = w / 2.0 / r;
                        (r * t.sin(), r * (1.0 - t.cos()), t)
                    }
                };
                let bend = deg.clamp(0.0, Self::MAX_SIDE_ANGLE_DEG).to_radians().max(2.0 * turn);
                let mut out = vec![(ahead(self.yaw), self.yaw)];
                for _ in 1..n {
                    let (c, yaw) = out[out.len() - 1];
                    let next = yaw - bend;
                    // The right edge, half the gap along each surface, then from the next panel's left edge to its middle.
                    let joint = add(add(c, yaw, ex, ez), yaw - turn, self.gap_m / 2.0, 0.0);
                    let left = add(joint, next + turn, self.gap_m / 2.0, 0.0);
                    out.push((add(left, next, ex, -ez), next));
                }
                out
            }
        }
    }

    /// The panels for a canvas of this size (the height follows the canvas aspect ratio).
    pub fn surface(&self, canvas: (u32, u32)) -> Surface {
        let n = self.panels.max(1);
        let w = self.width_m / n as f32;
        let h = self.width_m * canvas.1 as f32 / canvas.0.max(1) as f32;
        let radius = self.curve_radius();
        let panels = self.poses(w).into_iter().enumerate().map(|(i, (c, yaw))| {
            Screen { center: Vec3 { x: c.x, y: self.height_m, z: c.z }, yaw, pitch: 0.0, width_m: w, height_m: h,
                u_range: (i as f32 / n as f32, (i + 1) as f32 / n as f32), v_range: (0.0, 1.0),
                curve_radius_m: radius }
        }).collect();
        Surface { panels, canvas }
    }

    /// The screens when each panel shows its own region of the canvas (x, y, width, height in pixels; one per
    /// panel, left to right): two Mac displays of different sizes. Each panel keeps its region's aspect: all are
    /// as wide as in `surface`, a region with less height gives a lower panel. Other counts: `surface`.
    pub fn surface_regions(&self, canvas: (u32, u32), regions: &[(u32, u32, u32, u32)]) -> Surface {
        let mut s = self.surface(canvas);
        if regions.len() != s.panels.len() || regions.iter().any(|r| r.2 == 0 || r.3 == 0) {
            return s;
        }
        let (cw, ch) = (canvas.0.max(1) as f32, canvas.1.max(1) as f32);
        for (p, &(x, y, w, h)) in s.panels.iter_mut().zip(regions) {
            p.height_m = p.width_m * h as f32 / w as f32;
            p.u_range = (x as f32 / cw, (x + w) as f32 / cw);
            p.v_range = (y as f32 / ch, (y + h) as f32 / ch);
        }
        s
    }
}

/// Moves and resizes the screens with a controller: hold the grip while pointing at a screen to move it (it
/// follows the ray and keeps facing you); while holding, the stick pushes it away or pulls it closer (up/down)
/// and makes it bigger or smaller (right/left); a stick click puts it back in front of you.
#[derive(Debug, Default)]
pub struct Mover {
    grab: Option<Grab>,
    /// Steadies the screens while held: (yaw, height / ray length), radians.
    steady: Option<OneEuro>,
}

#[derive(Clone, Copy, Debug)]
struct Grab {
    hand: usize,
    /// Distance along the ray to the grabbed point.
    ray_m: f32,
    /// Layout yaw minus the grabbed point's yaw, and layout height minus the point's height.
    dyaw: f32,
    dy: f32,
}

/// Grip value that grabs, and the value below which a grab ends.
const GRIP_ON: f32 = 0.6;
const GRIP_OFF: f32 = 0.3;
const STICK_DEAD: f32 = 0.2;
/// Distance change at full stick, metres per second.
const PUSH_M_PER_S: f32 = 1.0;
/// Size change at full stick, fraction per second.
const GROW_PER_S: f32 = 0.6;

impl Mover {
    /// A screen is held now (send no pointer events for that hand).
    pub fn grabbing(&self) -> Option<usize> {
        self.grab.map(|g| g.hand)
    }

    /// Advances one frame. `head`: the head position and orientation (for recentring). Returns true when the
    /// layout changed.
    pub fn update(&mut self, layout: &mut Layout, surface: &Surface, hands: &[Hand; 2], head: Option<&Ray>, dt: f32)
        -> bool {
        if let Some(g) = self.grab
            && hands[g.hand].squeeze < GRIP_OFF
        {
            self.grab = None;
        }
        if self.grab.is_none() {
            self.steady = None;
        }
        if self.grab.is_none() {
            for (i, h) in hands.iter().enumerate() {
                if h.squeeze >= GRIP_ON
                    && let Some(ray) = h.ray
                    && let Some((p, _, _)) = surface.hit_point(&ray)
                {
                    let d = Vec3 { x: p.x - ray.position.x, y: p.y - ray.position.y, z: p.z - ray.position.z };
                    let ray_m = (d.x * d.x + d.y * d.y + d.z * d.z).sqrt();
                    self.grab = Some(Grab { hand: i, ray_m, dyaw: layout.yaw - (-p.x).atan2(-p.z),
                        dy: layout.height_m - p.y });
                    break;
                }
            }
        }
        let Some(mut g) = self.grab else { return false };
        let hand = hands[g.hand];
        let before = *layout;
        if hand.stick_click
            && let Some(head) = head
        {
            let f = head.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
            layout.yaw = (-f.x).atan2(-f.z);
            layout.height_m = head.position.y;
            self.grab = None;
            return *layout != before;
        }
        let stick = |v: f32| if v.abs() > STICK_DEAD { (v.abs() - STICK_DEAD) / (1.0 - STICK_DEAD) * v.signum() } else { 0.0 };
        // One thing at a time: the stick's bigger direction counts.
        let (sx, sy) = if hand.stick_x.abs() > hand.scroll.abs() { (hand.stick_x, 0.0) } else { (0.0, hand.scroll) };
        let push = stick(sy) * PUSH_M_PER_S * dt;
        if push != 0.0 {
            let d = (layout.distance_m + push).clamp(Layout::MIN_DISTANCE_M, Layout::MAX_DISTANCE_M);
            g.ray_m = (g.ray_m + d - layout.distance_m).max(0.1);
            layout.distance_m = d;
        }
        let grow = stick(sx) * GROW_PER_S * dt;
        if grow != 0.0 {
            layout.width_m = (layout.width_m * (1.0 + grow)).clamp(Layout::MIN_WIDTH_M, Layout::MAX_WIDTH_M);
        }
        if let Some(ray) = hand.ray {
            let dir = ray.orientation.rotate(Vec3 { x: 0.0, y: 0.0, z: -1.0 });
            let t = Vec3 { x: ray.position.x + dir.x * g.ray_m, y: ray.position.y + dir.y * g.ray_m,
                z: ray.position.z + dir.z * g.ray_m };
            // The yaw near the last one, so the filter never sees a jump of a full turn.
            let tau = std::f32::consts::TAU;
            let mut yaw = (-t.x).atan2(-t.z) + g.dyaw;
            if let Some(s) = &self.steady {
                yaw += ((s.pos.0 - yaw) / tau).round() * tau;
            }
            let (yaw, height) = OneEuro::step(&mut self.steady, &STEADY, (yaw, (t.y + g.dy) / g.ray_m), 1.0, dt);
            layout.yaw = yaw;
            layout.height_m = height * g.ray_m;
        }
        self.grab = Some(g);
        *layout != before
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
    /// Thumbstick left/right, -1..1 (right is positive).
    pub stick_x: f32,
    /// Thumbstick pressed.
    pub stick_click: bool,
    /// Grip, 0..1.
    pub squeeze: f32,
    /// The menu button.
    pub menu: bool,
    /// The keyboard button (shows or hides the keyboard).
    pub keyboard: bool,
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
    /// How much the cutoff grows with speed, per rad/s seen from the hand. Higher: less lag on fast moves.
    pub beta: f32,
    /// Cutoff for the speed estimate, Hz.
    pub d_cutoff_hz: f32,
}

/// The steadying of the pointer and of a held screen. Found with a simulation of a 9 Hz tremor, a quick flick and a
/// slow move; the user likes it in the headset (2026-12-08).
const STEADY: OneEuroConfig = OneEuroConfig { min_cutoff_hz: 0.7, beta: 35.0, d_cutoff_hz: 1.0 };

/// Tuning.
#[derive(Clone, Copy, Debug)]
pub struct PointerConfig {
    /// Thumbstick dead zone.
    pub dead_zone: f32,
    /// Wheel clicks per second at full stick. The response is curved (half the stick: a quarter of this), so a
    /// small tilt scrolls slowly for reading and a full tilt scrolls fast (user, 2026-11-24: 20/s was too slow).
    pub scroll_clicks_per_s: f32,
    /// Filter for the hit point; None uses the raw hit point.
    pub filter: Option<OneEuroConfig>,
    /// Trigger value (0..1) at which the pointer freezes, before the click: the hand moves while the finger pulls
    /// the trigger. Above 1: freeze only at the press.
    pub freeze_at: f32,
    /// A freeze puts the pointer where it was this long ago (before the hand started to move with the finger).
    pub lookback_s: f32,
    /// Trigger part pulled, no button down yet: the pointer follows the ray again when the ray is this far from the
    /// frozen point (radians, seen from the hand: the same hand movement at every distance).
    pub unfreeze_rad: f32,
    /// The same with a button held, or just after a release: this starts a drag.
    pub drag_rad: f32,
    /// After a release the pointer stays frozen this long, so a second click lands on the same point.
    pub hold_after_release_s: f32,
}

impl Default for PointerConfig {
    fn default() -> Self {
        // Unverified starting values: tune them in the headset (docs/m3-research.md).
        Self {
            dead_zone: 0.2,
            scroll_clicks_per_s: 60.0,
            filter: Some(STEADY),
            freeze_at: 0.15,
            lookback_s: 0.1,
            unfreeze_rad: 0.035,
            drag_rad: 0.022,
            hold_after_release_s: 0.3,
        }
    }
}

impl PointerConfig {
    /// No filter and no freezing: events go exactly where the ray points (for tests and debugging).
    pub fn raw() -> Self {
        Self { filter: None, freeze_at: 2.0, lookback_s: 0.0, unfreeze_rad: 0.0, drag_rad: 0.0, hold_after_release_s: 0.0,
            ..Default::default() }
    }
}

/// One Euro filter state for a 2D point.
#[derive(Clone, Copy, Debug)]
struct OneEuro {
    /// The last point that came in, and the filtered one.
    raw: (f32, f32),
    pos: (f32, f32),
    /// Filtered velocity. It has a direction, so a tremor (back and forth) averages out.
    vel: (f32, f32),
}

impl OneEuro {
    fn alpha(cutoff_hz: f32, dt: f32) -> f32 {
        let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff_hz.max(1e-3));
        1.0 / (1.0 + tau / dt)
    }

    /// `scale`: radians per unit of `x` (a point on a screen in metres: 1 / distance).
    fn step(state: &mut Option<Self>, cfg: &OneEuroConfig, x: (f32, f32), scale: f32, dt: f32) -> (f32, f32) {
        let Some(s) = state.as_mut() else {
            *state = Some(Self { raw: x, pos: x, vel: (0.0, 0.0) });
            return x;
        };
        if dt <= 0.0 {
            return s.pos;
        }
        let ad = Self::alpha(cfg.d_cutoff_hz, dt);
        s.vel.0 += ad * ((x.0 - s.raw.0) / dt - s.vel.0);
        s.vel.1 += ad * ((x.1 - s.raw.1) / dt - s.vel.1);
        s.raw = x;
        let a = Self::alpha(cfg.min_cutoff_hz + cfg.beta * s.vel.0.hypot(s.vel.1) * scale, dt);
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
    /// This pull of the trigger already froze the pointer once. A finger that rests on the trigger must not freeze
    /// it again and again: the trigger has to be let go first.
    pull_used: bool,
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
    pub fn update(&mut self, screen: &Surface, hand: &Hand, dt: f32) -> Vec<PointerEvent> {
        let mut out = Vec::new();
        self.time += dt.max(0.0);
        let hit_at = hand.ray.as_ref().and_then(|r| Some((r.position, screen.hit_point(r)?)));
        let hit = hit_at.map(|(_, (_, _, uv))| uv);
        // Metres from the hand to the screen: angles are seen from the hand.
        let reach = hit_at.map_or(1.0, |(o, (p, _, _))| {
            ((p.x - o.x).powi(2) + (p.y - o.y).powi(2) + (p.z - o.z).powi(2)).sqrt().max(0.1)
        });
        let (w, h) = screen.size_m();
        let filtered = match hit {
            Some((u, v)) => {
                let p = match &self.cfg.filter {
                    Some(f) => {
                        let m = OneEuro::step(&mut self.filter, f, (u * w, v * h), 1.0 / reach, dt);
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
        if !pulling {
            self.pull_used = false;
        }
        if !held && pulling && !self.pull_used
            && let Some(f) = filtered
        {
            self.pull_used = true;
            if self.frozen.is_none() {
                self.frozen = Some(self.looked_back(f));
            }
        }
        // The ray moved far from the frozen point: follow it again (a drag, if a button is held).
        let limit = if held || self.frozen_until.is_some() { self.cfg.drag_rad } else { self.cfg.unfreeze_rad };
        if let (Some(fz), Some(f)) = (self.frozen, filtered)
            && ((f.0 - fz.0) * w).hypot((f.1 - fz.1) * h) > limit * reach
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
        if want & !self.buttons != 0 {
            self.frozen_until = None; // a second click: hold the pointer as long as the button is down
        }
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
                self.scroll_accum += hand.scroll.signum() * mag * mag * self.cfg.scroll_clicks_per_s * dt;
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
    /// Changes the stick's scroll speed (wheel clicks per second at full tilt).
    pub fn set_scroll_speed(&mut self, clicks_per_s: f32) {
        self.cfg.scroll_clicks_per_s = clicks_per_s;
    }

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

    fn screen() -> Surface {
        Surface::single(Vec3 { x: 0.0, y: 0.0, z: -1.5 }, 1.6, 0.9, (3840, 2160))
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
    fn a_leaned_back_panel_is_hit_where_point_says() {
        // A keyboard on a desk: below and in front, its top edge leaning back by 30 degrees.
        let p = Screen { center: Vec3 { x: 0.1, y: -0.5, z: -0.6 }, yaw: 0.3, pitch: 30f32.to_radians(), width_m: 0.6,
            height_m: 0.3, u_range: (0.0, 1.0), v_range: (0.0, 1.0), curve_radius_m: None };
        for uv in [(0.5, 0.5), (0.1, 0.2), (0.9, 0.8)] {
            let target = p.point(uv, 0.0);
            let from = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
            let (dx, dy, dz) = (target.x - from.x, target.y - from.y, target.z - from.z);
            // The ray's -Z points at the target: yaw about Y, after a turn about X (negative looks down).
            let flat = (dx * dx + dz * dz).sqrt();
            let (yaw_a, down) = ((-dx).atan2(-dz), (dy).atan2(flat));
            let (sy, cy) = (yaw_a / 2.0).sin_cos();
            let (sx, cx) = (down / 2.0).sin_cos();
            let q = Quat { x: cy * sx, y: sy * cx, z: -sy * sx, w: cy * cx };
            let (_, (u, v)) = p.hit_local(&Ray { position: from, orientation: q }).expect("hit");
            assert!((u - uv.0).abs() < 1e-3 && (v - uv.1).abs() < 1e-3, "{uv:?} gave {u},{v}");
        }
        // The panel's normal (+Z) leans up toward the user.
        let n = p.orientation().rotate(Vec3 { x: 0.0, y: 0.0, z: 1.0 });
        assert!(n.y > 0.45 && n.y < 0.55, "normal {n:?}");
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
        ev = p.update(&s, &up, 0.1); // 60 clicks/s * 0.1 s = 6 clicks, each a press and a release
        assert_eq!(ev.len(), 12);
        assert_eq!(ev[..2], [
            PointerEvent { buttons: BTN_SCROLL_UP, x: 1920, y: 1080 },
            PointerEvent { buttons: 0, x: 1920, y: 1080 },
        ]);
        // Half the stick (past the dead zone): a quarter of the speed.
        let half = Hand { scroll: 0.2 + 0.8 * 0.5, ..up };
        let mut n = 0;
        for _ in 0..10 {
            n += p.update(&s, &half, 0.1).len() / 2;
        }
        assert_eq!(n, 15, "60 / 4 clicks per second for 1 s");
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
    fn a_finger_resting_on_the_trigger_does_not_hold_the_pointer_back() {
        let s = screen();
        let mut p = Pointer::new(PointerConfig { filter: None, ..Default::default() });
        for _ in 0..20 {
            p.update(&s, &aim(0.0, 0.0), DT);
        }
        // The trigger rests at 0.3. The hand moves 20 cm: after the first freeze the pointer follows every frame.
        let mut last = 1920;
        for k in 1..=40 {
            let x = 0.005 * k as f32;
            p.update(&s, &aim(x, 0.3), DT);
            let now = p.position().unwrap().0;
            assert!(now >= last, "the pointer never jumps back: {now} after {last}");
            if x > 0.06 {
                assert!((now as f32 - (1920.0 + x / 1.6 * 3840.0)).abs() < 2.0, "follows at {x} m: {now}");
            }
            last = now;
        }
        // A click from there still lands where the hand was just before.
        for _ in 0..20 {
            p.update(&s, &aim(0.2, 0.3), DT);
        }
        let ev = p.update(&s, &aim(0.21, 1.0), DT);
        assert_eq!(ev, vec![PointerEvent { buttons: BTN_LEFT, x: 2400, y: 1080 }]);
    }

    #[test]
    fn the_hand_may_move_as_much_far_away_as_near() {
        // The same hand turn while the finger pulls (1.5 degrees) on a screen at 0.8 m and one at 3 m.
        for d in [0.8, 3.0] {
            let s = Surface::single(Vec3 { x: 0.0, y: 0.0, z: -d }, 1.6, 0.9, (3840, 2160));
            let mut p = Pointer::new(PointerConfig { filter: None, ..Default::default() });
            let hand = |deg: f32, v: f32| Hand { ray: Some(Ray { position: Vec3::default(), orientation: yaw(deg) }),
                select: v >= 0.7, select_value: v, ..Default::default() };
            for _ in 0..20 {
                p.update(&s, &hand(0.0, 0.0), DT);
            }
            p.update(&s, &hand(0.5, 0.3), DT);
            p.update(&s, &hand(1.5, 0.6), DT);
            let ev = p.update(&s, &hand(1.2, 0.8), DT);
            assert_eq!(ev, vec![PointerEvent { buttons: BTN_LEFT, x: 1920, y: 1080 }], "at {d} m");
        }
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

    fn layout(panels: u32) -> Layout {
        Layout { yaw: 0.0, height_m: 0.0, distance_m: 1.5, width_m: 1.8 * panels as f32, panels, gap_m: 0.02,
            side_angle_deg: None, curve: 0.0 }
    }

    fn ray_at(from: Vec3, to: Vec3) -> Ray {
        let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
        let flat = (dx * dx + dz * dz).sqrt();
        let (yaw, down) = ((-dx).atan2(-dz), dy.atan2(flat));
        let (sy, cy) = (yaw / 2.0).sin_cos();
        let (sx, cx) = (down / 2.0).sin_cos();
        Ray { position: from, orientation: Quat { x: cy * sx, y: sy * cx, z: -sy * sx, w: cy * cx } }
    }

    fn curved(r: f32) -> Screen {
        Screen { center: Vec3 { x: 0.2, y: 0.1, z: -1.5 }, yaw: 0.0, pitch: 0.0, width_m: 1.8, height_m: 1.0,
            u_range: (0.0, 1.0), v_range: (0.0, 1.0), curve_radius_m: Some(r) }
    }

    #[test]
    fn curved_hits_centre_and_edges() {
        let s = curved(1.5);
        let o = Vec3 { x: 0.2, y: 0.1, z: -1.5 + 1.5 }; // on the axis: sees the screen at a constant distance
        let at = |u: f32, v: f32| s.hit_local(&ray_at(o, s.point((u, v), 0.0))).map(|(_, uv)| uv);
        for (u, v) in [(0.5, 0.5), (0.02, 0.5), (0.98, 0.5), (0.1, 0.1), (0.9, 0.9)] {
            let (hu, hv) = at(u, v).expect("hit");
            assert!((hu - u).abs() < 1e-3 && (hv - v).abs() < 1e-3, "{u},{v} -> {hu},{hv}");
        }
        // The middle is at `center`, the edges are nearer to the viewer.
        let m = s.point((0.5, 0.5), 0.0);
        assert!((m.x - 0.2).abs() < 1e-5 && (m.z + 1.5).abs() < 1e-5);
        assert!(s.point((0.0, 0.5), 0.0).z > m.z && s.point((1.0, 0.5), 0.0).z > m.z);
    }

    #[test]
    fn curved_point_and_hit_agree_from_off_axis() {
        let s = curved(2.0);
        let from = Vec3 { x: -0.3, y: 0.4, z: -0.2 };
        for uv in [(0.5, 0.5), (0.05, 0.3), (0.95, 0.7)] {
            let lifted = s.point(uv, 0.0);
            let (p, (u, v)) = s.hit_local(&ray_at(from, lifted)).expect("hit");
            assert!((u - uv.0).abs() < 1e-3 && (v - uv.1).abs() < 1e-3);
            assert!((p.x - lifted.x).abs() < 1e-3 && (p.z - lifted.z).abs() < 1e-3);
        }
        // A lift of 1 cm moves the point 1 cm toward the axis.
        let (a, b) = (s.point((0.1, 0.5), 0.0), s.point((0.1, 0.5), 0.01));
        let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt();
        assert!((d - 0.01).abs() < 1e-5);
    }

    #[test]
    fn huge_radius_is_flat() {
        let (c, f) = (curved(1e5), Screen { curve_radius_m: None, ..curved(1.0) });
        let from = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
        for uv in [(0.5, 0.5), (0.2, 0.3), (0.9, 0.8)] {
            let (pc, pf) = (c.point(uv, 0.0), f.point(uv, 0.0));
            assert!((pc.x - pf.x).abs() < 2e-3 && (pc.z - pf.z).abs() < 2e-3);
            let (_, a) = c.hit_local(&ray_at(from, pf)).unwrap();
            let (_, b) = f.hit_local(&ray_at(from, pf)).unwrap();
            assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3);
        }
    }

    #[test]
    fn curved_miss_is_none() {
        let s = curved(1.5);
        let o = Vec3 { x: 0.2, y: 0.1, z: 0.0 };
        let right = ray_at(o, Vec3 { x: 3.0, y: 0.1, z: -1.5 }); // far to the right of the edge
        let up = ray_at(o, Vec3 { x: 0.2, y: 3.0, z: -1.5 });
        let back = ray_at(o, Vec3 { x: 0.2, y: 0.1, z: 1.5 });
        assert!(s.hit_local(&right).is_none() && s.hit_local(&up).is_none() && s.hit_local(&back).is_none());
    }

    #[test]
    fn arc_is_never_more_than_180_degrees_and_yaw_follows_the_surface() {
        let s = curved(0.1); // too small: raised to width / PI
        assert!((s.radius().unwrap() - 1.8 / std::f32::consts::PI).abs() < 1e-6);
        assert!((s.yaw_at(0.0) - s.yaw_at(1.0) - std::f32::consts::PI).abs() < 1e-4);
        assert!((s.yaw_at(0.5) - s.yaw).abs() < 1e-6);
        assert_eq!(Screen { curve_radius_m: None, ..s }.yaw_at(0.0), 0.0);
    }

    #[test]
    fn two_screens_with_full_curve_meet_with_only_the_gap() {
        let mut l = layout(2);
        l.curve = 1.0;
        let s = l.surface((3840, 1080));
        let r = s.panels[0].radius().unwrap();
        assert!((r - 1.5).abs() < 1e-4, "a circle around the user");
        // Right edge of the left screen and left edge of the right screen.
        let a = s.panels[0].point((1.0, 0.5), 0.0);
        let b = s.panels[1].point((0.0, 0.5), 0.0);
        let gap = ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt();
        // Both edges are on the circle round the origin, 2 cm of arc apart (the chord is a little shorter).
        assert!((gap - 0.02).abs() < 1e-4, "gap {gap}");
        for p in [a, b] {
            assert!(((p.x * p.x + p.z * p.z).sqrt() - 1.5).abs() < 1e-3);
        }
    }

    #[test]
    fn two_curved_screens_with_an_angle_meet_with_only_the_gap() {
        for curve in [0.5, 1.0] {
            for side in [0.0, 40.0, 70.0, 90.0] {
                let mut l = layout(2);
                (l.curve, l.side_angle_deg) = (curve, Some(side));
                let s = l.surface((7680, 2160));
                let a = s.panels[0].point((1.0, 0.5), 0.0);
                let b = s.panels[1].point((0.0, 0.5), 0.0);
                let gap = ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt();
                assert!(gap > 0.013 && gap < 0.0201, "curve {curve}, {side} degrees: gap {gap}");
                // No part of the second screen is in front of or behind the first one, seen from the user.
                let angle = |p: Vec3| (-p.x).atan2(-p.z);
                let edge = angle(a);
                for k in 1..=20 {
                    let p = s.panels[1].point((k as f32 / 20.0, 0.5), 0.0);
                    assert!(angle(p) < edge || p.z > 0.0, "curve {curve}, {side} degrees, at {k}");
                }
            }
        }
    }

    #[test]
    fn a_held_screen_does_not_shake_with_the_hand() {
        let mut l = layout(1);
        let mut m = Mover::default();
        let s = l.surface((3840, 2160));
        let (mut min, mut max) = (f32::MAX, f32::MIN);
        for k in 0..144 {
            // A 9 Hz tremor of +-0.2 degrees.
            let a = 0.2 * (k as f32 * DT * 9.0 * std::f32::consts::TAU).sin();
            m.update(&mut l, &s, &[Hand::default(), grip(ray_yaw(a), 1.0)], None, DT);
            if k > 36 {
                (min, max) = (min.min(deg(l.yaw)), max.max(deg(l.yaw)));
            }
        }
        assert!(max - min < 0.1, "0.4 degrees of tremor became {}", max - min);
    }

    fn ray_yaw(deg: f32) -> Ray {
        Ray { position: Vec3::default(), orientation: yaw(deg) }
    }

    fn deg(r: f32) -> f32 {
        r.to_degrees()
    }

    #[test]
    fn turned_panel_is_hit_in_its_middle() {
        let mut l = layout(1);
        l.yaw = 30f32.to_radians();
        let s = l.surface((3840, 2160));
        let (u, v) = s.hit(&ray_yaw(30.0)).unwrap();
        assert!((u - 0.5).abs() < 1e-4 && (v - 0.5).abs() < 1e-4, "{u} {v}");
        // The 1.8 m panel at 1.5 m is 62 degrees wide: 30 degrees off hits near its edge, 40 degrees misses.
        assert!(s.hit(&ray_yaw(0.0)).is_some_and(|(u, _)| u > 0.95));
        assert_eq!(s.hit(&ray_yaw(-10.0)), None);
        let (i, c) = s.locate((0.5, 0.5), 0.0).unwrap();
        assert_eq!(i, 0);
        assert!((c.x - s.panels[0].center.x).abs() < 1e-5 && (c.z - s.panels[0].center.z).abs() < 1e-5);
    }

    #[test]
    fn two_panels_split_the_canvas_left_to_right() {
        let s = layout(2).surface((7680, 2160));
        assert_eq!(s.panels.len(), 2);
        assert!(s.panels[0].yaw > 0.0 && s.panels[1].yaw < 0.0, "first panel on the left");
        assert_eq!(s.panels[0].u_range, (0.0, 0.5));
        // Straight at each panel's middle.
        let (u0, _) = s.hit(&ray_yaw(deg(s.panels[0].yaw))).unwrap();
        let (u1, _) = s.hit(&ray_yaw(deg(s.panels[1].yaw))).unwrap();
        assert!((u0 - 0.25).abs() < 1e-3 && (u1 - 0.75).abs() < 1e-3, "{u0} {u1}");
        // Each panel keeps the canvas aspect for its half: 1.8 m wide, 1.8 * 2160 / 3840 high.
        assert!((s.panels[0].height_m - 1.8 * 2160.0 / 3840.0).abs() < 1e-4);
        assert_eq!(s.locate((0.75, 0.5), 0.0).map(|(i, _)| i), Some(1));
    }

    #[test]
    fn two_panels_of_different_sizes() {
        // Display 1 2624x1696, display 2 3840x2160, side by side: canvas 6464x2160.
        let s = layout(2).surface_regions((6464, 2160), &[(0, 0, 2624, 1696), (2624, 0, 3840, 2160)]);
        let (a, b) = (s.panels[0], s.panels[1]);
        assert!((a.u_range.1 - 2624.0 / 6464.0).abs() < 1e-6 && (a.v_range.1 - 1696.0 / 2160.0).abs() < 1e-6);
        assert!((a.height_m - a.width_m * 1696.0 / 2624.0).abs() < 1e-5, "keeps display 1's aspect");
        assert!((b.height_m - b.width_m * 2160.0 / 3840.0).abs() < 1e-5);
        // The middle of each panel is the middle of its display.
        let (u0, v0) = s.hit(&ray_yaw(deg(a.yaw))).unwrap();
        assert!((u0 * 6464.0 - 1312.0).abs() < 2.0 && (v0 * 2160.0 - 848.0).abs() < 2.0, "{u0} {v0}");
        // Below display 1 is no screen.
        assert_eq!(s.locate((0.2, 0.9), 0.0), None);
        assert_eq!(s.locate((0.2, 0.5), 0.0).map(|(i, _)| i), Some(0));
        // Wrong count: the even split.
        assert_eq!(layout(2).surface_regions((6464, 2160), &[(0, 0, 10, 10)]), layout(2).surface((6464, 2160)));
    }

    #[test]
    fn three_and_four_panels_split_the_canvas() {
        for n in [3u32, 4] {
            for side in [None, Some(20.0)] {
                let mut l = layout(n);
                l.side_angle_deg = side;
                let s = l.surface((3840 * n, 2160));
                assert_eq!(s.panels.len(), n as usize);
                for (i, p) in s.panels.iter().enumerate() {
                    let (a, b) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
                    assert!((p.u_range.0 - a).abs() < 1e-5 && (p.u_range.1 - b).abs() < 1e-5);
                    assert!((p.width_m - 1.8).abs() < 1e-5);
                    // Pointing at the middle of a panel hits that panel's middle.
                    let c = p.center;
                    let ray = Ray { position: Vec3::default(), orientation: yaw(deg((-c.x).atan2(-c.z))) };
                    let (u, v) = s.hit(&ray).expect("panel hit");
                    assert!((u - (a + b) / 2.0).abs() < 1e-3 && (v - 0.5).abs() < 1e-3, "{n} {side:?} {i}: {u} {v}");
                }
                // The regions of a 4-column canvas give one region per panel.
                let regions: Vec<_> = (0..n).map(|i| (i * 3840, 0, 3840, 2160)).collect();
                assert_eq!(l.surface_regions((3840 * n, 2160), &regions).panels.len(), n as usize);
            }
        }
    }

    #[test]
    fn side_angle_keeps_the_first_screen_in_front() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let mut l = layout(2);
        assert!(near(l.arc_angle_deg(), 2.0 * (0.91f32 / 1.5).atan().to_degrees()), "auto: the arc");
        // Flat: the second screen continues the first, to the right.
        l.side_angle_deg = Some(0.0);
        let s = l.surface((7680, 2160));
        let (a, b) = (s.panels[0], s.panels[1]);
        assert!(near(a.yaw, 0.0) && near(a.center.x, 0.0) && near(a.center.z, -1.5), "first in front");
        assert!(near(b.yaw, 0.0) && near(b.center.x, 1.82) && near(b.center.z, -1.5), "{:?}", b.center);
        // 30 degrees: turned toward the user, its left edge on the first one's right edge (plus the gap).
        l.side_angle_deg = Some(30.0);
        let b = l.surface((7680, 2160)).panels[1];
        assert!(near(b.yaw, -30f32.to_radians()));
        let left = rotate_y(Vec3 { x: -0.91, y: 0.0, z: 0.0 }, b.yaw);
        assert!(near(b.center.x + left.x, 0.91) && near(b.center.z + left.z, -1.5), "{:?}", b.center);
        assert!(b.center.z > -1.5, "the side screen comes toward the user");
        // The menu and the stats panel go by the first screen.
        assert!(near(l.left_edge(), (0.9f32 / 1.5).atan()));
        // Pointing at the second screen's middle hits its middle.
        let (u, _) = l.surface((7680, 2160)).hit(&Ray { position: Vec3::default(), orientation:
            yaw(deg((-b.center.x).atan2(-b.center.z))) }).unwrap();
        assert!((u - 0.75).abs() < 1e-3, "{u}");
    }

    fn grip(r: Ray, squeeze: f32) -> Hand {
        Hand { ray: Some(r), squeeze, ..Default::default() }
    }

    #[test]
    fn grip_moves_the_screen_with_the_ray() {
        let mut l = layout(1);
        let mut m = Mover::default();
        let idle = Hand::default();
        let s = l.surface((3840, 2160));
        assert!(!m.update(&mut l, &s, &[idle, grip(ray_yaw(0.0), 1.0)], None, DT));
        assert_eq!(m.grabbing(), Some(1));
        for _ in 0..72 {
            m.update(&mut l, &s, &[idle, grip(ray_yaw(20.0), 1.0)], None, DT);
        }
        assert!((deg(l.yaw) - 20.0).abs() < 0.1, "yaw {}", deg(l.yaw));
        assert!((l.distance_m - 1.5).abs() < 1e-5, "distance kept");
        // Let go: no more changes.
        m.update(&mut l, &s, &[idle, grip(ray_yaw(20.0), 0.0)], None, DT);
        assert_eq!(m.grabbing(), None);
        assert!(!m.update(&mut l, &s, &[idle, grip(ray_yaw(-20.0), 0.0)], None, DT));
    }

    #[test]
    fn grip_and_stick_push_and_resize() {
        let mut l = layout(1);
        let mut m = Mover::default();
        let s = l.surface((3840, 2160));
        let h = |scroll, stick_x| Hand { scroll, stick_x, ..grip(ray_yaw(0.0), 1.0) };
        m.update(&mut l, &s, &[Hand::default(), h(0.0, 0.0)], None, DT);
        m.update(&mut l, &s, &[Hand::default(), h(1.0, 0.0)], None, 0.5);
        assert!((l.distance_m - 2.0).abs() < 1e-3, "pushed 0.5 m: {}", l.distance_m);
        m.update(&mut l, &s, &[Hand::default(), h(0.0, 1.0)], None, 0.5);
        assert!((l.width_m - 1.8 * 1.3).abs() < 1e-3, "grew 30 %: {}", l.width_m);
        m.update(&mut l, &s, &[Hand::default(), h(-1.0, 0.0)], None, 100.0);
        assert_eq!(l.distance_m, Layout::MIN_DISTANCE_M);
    }

    #[test]
    fn stick_click_recentres_in_front_of_the_head() {
        let mut l = layout(1);
        let mut m = Mover::default();
        let s = l.surface((3840, 2160));
        m.update(&mut l, &s, &[Hand::default(), grip(ray_yaw(0.0), 1.0)], None, DT);
        let head = Ray { position: Vec3 { x: 0.0, y: 0.3, z: 0.0 }, orientation: yaw(40.0) };
        let click = Hand { stick_click: true, ..grip(ray_yaw(0.0), 1.0) };
        assert!(m.update(&mut l, &s, &[Hand::default(), click], Some(&head), DT));
        assert!((deg(l.yaw) - 40.0).abs() < 0.1 && (l.height_m - 0.3).abs() < 1e-5);
    }

    #[test]
    fn dynamic_resolution_follows_the_screen_width() {
        assert_eq!(layout(1).dynamic_pixels(2.0), (3840, 2160), "default screen: 1920x1080 points at 2x");
        let mut l = layout(1);
        l.width_m = 0.9;
        assert_eq!(l.dynamic_pixels(2.0), (1920, 1080), "half as wide: half the points");
        assert_eq!(layout(2).dynamic_pixels(2.0), (7680, 2160), "two 16:9 panels");
    }
}
