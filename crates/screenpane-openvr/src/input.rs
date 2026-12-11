// SPDX-License-Identifier: AGPL-3.0-or-later
//! Controllers through IVRInput (ADR 0012, step 3): one action set with
//! default bindings for `frame_controller` (button names from SteamVR's own
//! `frame_controller_profile.json`), `oculus_touch` and `knuckles`, and the action set priority
//! that lets a game keep its input when the ray is not on ScreenPane.
//!
//! Games keep their input only if the SteamVR developer setting "Experimental overlay input overrides" is on
//! (`openvr.h`, near `k_nActionSetOverlayGlobalPriorityMin`). With the setting off, the high priority does nothing
//! and the game and ScreenPane both get the input.

use std::ffi::{CString, c_char};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, anyhow};
use screenpane_input::{Hand, Ray};
use tracing::{debug, info, warn};

use crate::runtime::{HmdMatrix34_t, Runtime, Universe, call};
use crate::sys;

/// The files that go to the disk: the action manifest and the default bindings. Name and text.
const FILES: [(&str, &str); 4] = [
    ("actions.json", include_str!("../actions/actions.json")),
    ("bindings_frame_controller.json", include_str!("../actions/bindings_frame_controller.json")),
    ("bindings_oculus_touch.json", include_str!("../actions/bindings_oculus_touch.json")),
    ("bindings_knuckles.json", include_str!("../actions/bindings_knuckles.json")),
];

const SET: &str = "/actions/screenpane";
const ACTIONS: [&str; 9] =
    ["aim", "click", "click_value", "right_click", "scroll", "grip", "recentre", "menu", "keyboard"];
const HAND_PATHS: [&str; 2] = ["/user/hand/left", "/user/hand/right"];

/// Priority of the action set for a hand whose ray is on ScreenPane (see `choose_high`). SteamVR gives such a set
/// the input before the game's. Needs the developer setting "Experimental overlay input overrides".
pub const HIGH_PRIORITY: i32 = sys::k_nActionSetOverlayGlobalPriorityMin;

/// A trigger or grip pulled more than this counts as held.
const HOLD_LEVEL: f32 = 0.5;

/// Should this hand's action set have the high priority in the next update?
/// - `on_ui`: the hand's ray was on a ScreenPane panel in the last frame.
/// - `was_high`: the hand had the high priority in the last update.
/// - `holding`: the hand holds the trigger or the grip now.
///
/// A hand on a panel takes the input. A hand that holds the trigger or the grip keeps it until it lets go, also
/// when the ray leaves the panel (a drag or a screen move is not cut). A hand that holds the trigger on a game
/// object and then points at a panel takes the input, too.
pub fn choose_high(on_ui: bool, was_high: bool, holding: bool) -> bool {
    on_ui || (was_high && holding)
}

/// The trigger clicks at `CLICK_ON` and lets go below `CLICK_OFF`. The Frame's own trigger click comes only at the very
/// end of the pull (user, 2026-12-08). The first fix used 0.7 (SteamVR's value for a trigger used as a button,
/// `resources/input/remapping_templates.json`); the user asked for 0.6 on 2026-12-11. The menu, the keyboard and the
/// PIN pad all get their click from this value (`Hand::select`), so one number is enough.
const CLICK_ON: f32 = 0.6;
const CLICK_OFF: f32 = 0.45;

/// Is the trigger clicked at this pull (0..1)? `was`: it was clicked in the last frame.
pub fn trigger_clicked(was: bool, pull: f32) -> bool {
    pull >= if was { CLICK_OFF } else { CLICK_ON }
}

/// True if the hand holds the trigger or the grip.
pub fn is_holding(hand: &Hand) -> bool {
    hand.select || hand.select_value > HOLD_LEVEL || hand.squeeze > HOLD_LEVEL
}

/// The folder for the manifest: `$XDG_DATA_HOME/screenpane/openvr`, else `~/.local/share/screenpane/openvr`.
fn data_dir() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => Path::new(&std::env::var_os("HOME").context("HOME is not set")?).join(".local/share"),
    };
    Ok(base.join("screenpane/openvr"))
}

fn write_files(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    for (name, text) in FILES {
        std::fs::write(dir.join(name), text).with_context(|| format!("writing {name}"))?;
    }
    Ok(())
}

fn check(e: sys::EVRInputError, call: &str) -> Result<()> {
    if e == sys::EVRInputError_VRInputError_None {
        Ok(())
    } else {
        Err(anyhow!("{call} failed (EVRInputError {e})"))
    }
}

/// Handles of the actions.
#[derive(Clone, Copy, Default)]
struct Handles {
    aim: sys::VRActionHandle_t,
    click: sys::VRActionHandle_t,
    click_value: sys::VRActionHandle_t,
    right_click: sys::VRActionHandle_t,
    scroll: sys::VRActionHandle_t,
    grip: sys::VRActionHandle_t,
    recentre: sys::VRActionHandle_t,
    menu: sys::VRActionHandle_t,
    keyboard: sys::VRActionHandle_t,
}

/// The controllers. `update` once per frame, then `read` for each hand.
pub struct Input {
    rt: Rc<Runtime>,
    set: sys::VRActionSetHandle_t,
    actions: Handles,
    /// "/user/hand/left" and "/user/hand/right" as device restrictions.
    sources: [sys::VRInputValueHandle_t; 2],
    /// Was the pose action active in the last read? None = not logged yet.
    active: [Option<bool>; 2],
    type_logged: [bool; 2],
    /// The trigger is clicked (`trigger_clicked`).
    trigger: [bool; 2],
    update_warned: bool,
}

impl Input {
    /// Writes the manifest and the bindings, gives SteamVR the manifest and gets the handles.
    pub fn new(rt: &Rc<Runtime>) -> Result<Self> {
        let dir = data_dir()?;
        write_files(&dir)?;
        let manifest = dir.join("actions.json");
        let path = CString::new(manifest.to_str().context("the manifest path is not UTF-8")?)?;
        let t = rt.input();
        check(call!(t, SetActionManifestPath(path.as_ptr() as *mut c_char)), "SetActionManifestPath")?;
        let get_action = |name: &str| -> Result<sys::VRActionHandle_t> {
            let n = CString::new(format!("{SET}/in/{name}"))?;
            let mut h = 0;
            check(call!(t, GetActionHandle(n.as_ptr() as *mut c_char, &mut h)), &format!("GetActionHandle({name})"))?;
            Ok(h)
        };
        let mut set = 0;
        let n = CString::new(SET)?;
        check(call!(t, GetActionSetHandle(n.as_ptr() as *mut c_char, &mut set)), "GetActionSetHandle")?;
        let actions = Handles {
            aim: get_action(ACTIONS[0])?,
            click: get_action(ACTIONS[1])?,
            click_value: get_action(ACTIONS[2])?,
            right_click: get_action(ACTIONS[3])?,
            scroll: get_action(ACTIONS[4])?,
            grip: get_action(ACTIONS[5])?,
            recentre: get_action(ACTIONS[6])?,
            menu: get_action(ACTIONS[7])?,
            keyboard: get_action(ACTIONS[8])?,
        };
        let mut sources = [0; 2];
        for (s, p) in sources.iter_mut().zip(HAND_PATHS) {
            let n = CString::new(p)?;
            check(call!(t, GetInputSourceHandle(n.as_ptr() as *mut c_char, s)), "GetInputSourceHandle")?;
        }
        info!("controller actions loaded from {}", dir.display());
        Ok(Self { rt: rt.clone(), set, actions, sources, active: [None; 2], type_logged: [false; 2],
            trigger: [false; 2], update_warned: false })
    }

    /// Syncs the action state. `high[i]`: hand i gets the high priority (see `choose_high`).
    pub fn update(&mut self, high: [bool; 2]) -> Result<()> {
        let mut sets = [0, 1].map(|i| sys::VRActiveActionSet_t {
            ulActionSet: self.set,
            ulRestrictedToDevice: self.sources[i],
            ulSecondaryActionSet: 0,
            unPadding: 0,
            nPriority: if high[i] { HIGH_PRIORITY } else { 0 },
        });
        let e = call!(self.rt.input(), UpdateActionState(sets.as_mut_ptr(),
            std::mem::size_of::<sys::VRActiveActionSet_t>() as u32, sets.len() as u32));
        let r = check(e, "UpdateActionState");
        if let Err(e) = &r
            && !self.update_warned
        {
            self.update_warned = true;
            warn!("{e:#}");
        }
        r
    }

    /// Reads hand `i` (0 left, 1 right). `to_local` turns a pose in
    /// the standing universe into the app space. A hand whose actions are not active gives the default `Hand`.
    pub fn read(&mut self, i: usize, to_local: &dyn Fn(&HmdMatrix34_t) -> Ray) -> Hand {
        match self.try_read(i, to_local) {
            Ok(h) => h,
            Err(e) => {
                debug!("reading hand {i}: {e:#}");
                Hand::default()
            }
        }
    }

    fn try_read(&mut self, i: usize, to_local: &dyn Fn(&HmdMatrix34_t) -> Ray) -> Result<Hand> {
        let (t, src, a) = (self.rt.input(), self.sources[i], self.actions);
        let mut hand = Hand::default();

        // The pose now, not a predicted one: a prediction makes every small shake of the hand bigger. ("For next
        // frame" gives the poses of `WaitGetPoses`, which an overlay never calls.)
        let mut pose = unsafe { std::mem::zeroed::<sys::InputPoseActionData_t>() };
        let e = call!(t, GetPoseActionDataRelativeToNow(a.aim, Universe::Standing.raw(), 0.0, &mut pose,
            std::mem::size_of::<sys::InputPoseActionData_t>() as u32, src));
        check(e, "GetPoseActionDataRelativeToNow")?;
        let active = pose.bActive;
        if self.active[i] != Some(active) {
            info!("{} controller actions are {}", HAND_PATHS[i], if active { "active" } else { "inactive" });
            self.active[i] = Some(active);
        }
        if active && !self.type_logged[i] {
            self.type_logged[i] = true;
            self.log_controller_type(i, pose.activeOrigin);
        }
        if !active {
            self.trigger[i] = false;
            return Ok(hand);
        }
        if pose.pose.bPoseIsValid {
            hand.ray = Some(to_local(&pose.pose.mDeviceToAbsoluteTracking));
        }

        let digital = |h: sys::VRActionHandle_t| -> Result<bool> {
            let mut d = unsafe { std::mem::zeroed::<sys::InputDigitalActionData_t>() };
            let e = call!(t, GetDigitalActionData(h, &mut d, std::mem::size_of::<sys::InputDigitalActionData_t>() as u32, src));
            check(e, "GetDigitalActionData")?;
            Ok(d.bActive && d.bState)
        };
        // (active, x, y)
        let analog = |h: sys::VRActionHandle_t| -> Result<(bool, f32, f32)> {
            let mut d = unsafe { std::mem::zeroed::<sys::InputAnalogActionData_t>() };
            let e = call!(t, GetAnalogActionData(h, &mut d, std::mem::size_of::<sys::InputAnalogActionData_t>() as u32, src));
            check(e, "GetAnalogActionData")?;
            Ok((d.bActive, d.x, d.y))
        };
        // Left click: the trigger pulled far enough, or a button (the bumper; a trigger with no analog value).
        let button = digital(a.click)?;
        let (val_active, val, _) = analog(a.click_value)?;
        let pull = if val_active { val } else { 0.0 };
        self.trigger[i] = trigger_clicked(self.trigger[i], pull);
        hand.select = button || self.trigger[i];
        hand.select_value = if button { 1.0 } else { pull };
        hand.secondary = digital(a.right_click)?;
        let (scroll_active, x, y) = analog(a.scroll)?;
        if scroll_active {
            hand.stick_x = x;
            hand.scroll = y;
        }
        let (grip_active, grip, _) = analog(a.grip)?;
        hand.squeeze = if grip_active { grip } else { 0.0 };
        hand.stick_click = digital(a.recentre)?;
        hand.menu = digital(a.menu)?;
        hand.keyboard = digital(a.keyboard)?;
        Ok(hand)
    }

    /// Logs the controller type string of the device behind `origin` (once per hand), to see what SteamVR calls
    /// the Frame's controllers.
    fn log_controller_type(&self, i: usize, origin: sys::VRInputValueHandle_t) {
        let mut info = unsafe { std::mem::zeroed::<sys::InputOriginInfo_t>() };
        let size = std::mem::size_of::<sys::InputOriginInfo_t>() as u32;
        let ok = (|| -> Result<()> {
            check(call!(self.rt.input(), GetOriginTrackedDeviceInfo(origin, &mut info, size)),
                "GetOriginTrackedDeviceInfo")
        })();
        match ok {
            Ok(()) => info!("{} controller: device {}, type \"{}\"", HAND_PATHS[i], info.trackedDeviceIndex,
                self.rt.controller_type(info.trackedDeviceIndex)),
            Err(e) => debug!("controller type: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::HashSet;

    #[test]
    fn priority_rules() {
        // A hand on a panel takes the input.
        assert!(choose_high(true, false, false));
        // Off the panel with nothing held: back to the game.
        assert!(!choose_high(false, true, false));
        // A hold that began on the panel is kept when the ray leaves it.
        assert!(choose_high(false, true, true));
        // A hold that began elsewhere (the game) does not take the input by itself.
        assert!(!choose_high(false, false, true));
        assert!(!choose_high(false, false, false));
    }

    #[test]
    fn the_trigger_clicks_before_the_end_of_the_pull() {
        assert!(!trigger_clicked(false, 0.55));
        assert!(trigger_clicked(false, 0.6), "60% is enough (user, 2026-12-11)");
        assert!(trigger_clicked(true, 0.5), "a small slip does not let go");
        assert!(!trigger_clicked(true, 0.4));
    }

    #[test]
    fn holding_means_trigger_or_grip() {
        assert!(!is_holding(&Hand::default()));
        assert!(is_holding(&Hand { select: true, ..Hand::default() }));
        assert!(is_holding(&Hand { select_value: 0.8, ..Hand::default() }));
        assert!(is_holding(&Hand { squeeze: 0.9, ..Hand::default() }));
        assert!(!is_holding(&Hand { squeeze: 0.2, select_value: 0.1, ..Hand::default() }));
    }

    fn json(name: &str) -> Value {
        let text = FILES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no file {name}")).1;
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    #[test]
    fn manifest_has_all_actions_and_every_binding_file() {
        let m = json("actions.json");
        let names: HashSet<&str> = m["actions"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
        for a in ACTIONS {
            assert!(names.contains(format!("{SET}/in/{a}").as_str()), "missing action {a}");
        }
        assert_eq!(names.len(), ACTIONS.len());
        for b in m["default_bindings"].as_array().unwrap() {
            let url = b["binding_url"].as_str().unwrap();
            assert!(FILES.iter().any(|(n, _)| *n == url), "binding file {url} is not built in");
            assert_eq!(json(url)["controller_type"], b["controller_type"], "{url}");
        }
        let types: Vec<&str> = m["default_bindings"].as_array().unwrap().iter()
            .map(|b| b["controller_type"].as_str().unwrap()).collect();
        assert_eq!(types, ["frame_controller", "oculus_touch", "knuckles"]);
    }

    #[test]
    fn every_bound_action_is_in_the_manifest() {
        let m = json("actions.json");
        let names: HashSet<String> = m["actions"].as_array().unwrap().iter()
            .map(|a| a["name"].as_str().unwrap().to_string()).collect();
        for (file, _) in FILES.iter().skip(1) {
            let b = json(file);
            let set = &b["bindings"][SET];
            assert!(set.is_object(), "{file}: no bindings for {SET}");
            let mut outputs: HashSet<String> = HashSet::new();
            for p in set["poses"].as_array().unwrap() {
                outputs.insert(p["output"].as_str().unwrap().to_string());
            }
            for s in set["sources"].as_array().unwrap() {
                for (_, input) in s["inputs"].as_object().unwrap() {
                    outputs.insert(input["output"].as_str().unwrap().to_string());
                }
            }
            for o in &outputs {
                assert!(names.contains(o), "{file}: binds {o}, which is not in the manifest");
            }
            // Every action is bound at least once (Index has no menu button; the keyboard button is Frame only).
            for n in names.iter().filter(|n| !(*file == "bindings_knuckles.json" && n.ends_with("/menu"))
                && (*file == "bindings_frame_controller.json" || !n.ends_with("/keyboard"))) {
                assert!(outputs.contains(n), "{file}: {n} has no binding");
            }
        }
    }
}
