//! Remembers where the window was left. This decides what to save and where to open. `main.rs` asks
//! the window.

use serde::{Deserialize, Serialize};
use tetherless_client::{Engine, Error};

/// How much of the title bar must be in sight to drag the window by, at a scale of 1.
const GRIP: f64 = 100.0;
/// About how tall a title bar is, at a scale of 1.
const TITLE: f64 = 32.0;

/// Part of the desktop, in real pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    /// How wide and how tall the part is that both have.
    fn shared(self, other: Self) -> (i64, i64) {
        let along = |a: i32, long: u32, b: i32, other: u32| {
            let end = (i64::from(a) + i64::from(long)).min(i64::from(b) + i64::from(other));
            (end - i64::from(a.max(b))).max(0)
        };
        (
            along(self.x, self.width, other.x, other.width),
            along(self.y, self.height, other.y, other.height),
        )
    }

    /// Where it is on its way there, from 0 to 1. It starts and ends slowly.
    pub fn towards(self, to: Self, part: f64) -> Self {
        let part = part.clamp(0.0, 1.0);
        let part = part * part * (3.0 - 2.0 * part);
        // By its edges, so that each only moves one way.
        let edges = |a: i32, long: u32, b: i32, other: u32| {
            let edge = |a: f64, b: f64| (a + (b - a) * part).round();
            let start = edge(a.into(), b.into());
            let end = edge(
                f64::from(a) + f64::from(long),
                f64::from(b) + f64::from(other),
            );
            (start as i32, (end - start) as u32)
        };
        let (x, width) = edges(self.x, self.width, to.x, to.width);
        let (y, height) = edges(self.y, self.height, to.y, to.height);
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// A monitor. Its name can change when the PC restarts, so it is known by where it is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    pub area: Area,
    pub scale: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    pub screen: Screen,
    /// Without the taskbar.
    pub free: Area,
}

impl Monitor {
    /// Windows counts a normal place from the end of a taskbar at the left or the top.
    pub fn with_taskbar(&self, at: Area) -> Area {
        let (all, free) = (self.screen.area, self.free);
        Area {
            x: at.x.saturating_add(free.x.saturating_sub(all.x)),
            y: at.y.saturating_add(free.y.saturating_sub(all.y)),
            ..at
        }
    }

    /// The other way round.
    pub fn without_taskbar(&self, at: Area) -> Area {
        let (all, free) = (self.screen.area, self.free);
        Area {
            x: at.x.saturating_sub(free.x.saturating_sub(all.x)),
            y: at.y.saturating_sub(free.y.saturating_sub(all.y)),
            ..at
        }
    }

    /// Where a maximised window with this frame is. The frame is out of sight, but not the title bar.
    pub fn filled(&self, frame: (u32, u32)) -> Area {
        let (free, side) = (self.free, frame.0 / 2);
        Area {
            x: free.x.saturating_sub_unsigned(side),
            y: free.y.saturating_sub_unsigned(side),
            width: free.width.saturating_add(2 * side),
            height: free.height.saturating_add(2 * side),
        }
    }

    /// In the middle of this monitor. The size is at a scale of 1. `frame` is how much wider and taller the
    /// frame is, or a guess before there is a window.
    pub fn middle(&self, (width, height): (f64, f64), frame: Option<(u32, u32)>) -> Place {
        let (free, scale) = (self.free, self.screen.scale);
        let frame = frame.unwrap_or((0, (TITLE * scale) as u32));
        let nowhere = Place {
            window: Area {
                x: free
                    .x
                    .saturating_add((free.width.saturating_sub(frame.0) / 2) as i32),
                y: free
                    .y
                    .saturating_add((free.height.saturating_sub(frame.1) / 2) as i32),
                width: 0,
                height: 0,
            },
            frame,
            maximised: false,
            screen: self.screen,
        };
        let size = |size: f64| (size * scale).round() as u32;
        nowhere.resized((size(width), size(height)), self)
    }
}

/// Saved in the encrypted profile.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Where the frame starts, and the size inside it. If it is maximised, this is what it goes back
    /// to afterwards.
    pub window: Area,
    /// How much wider and taller the frame is.
    pub frame: (u32, u32),
    pub maximised: bool,
    pub screen: Screen,
}

impl Place {
    /// If it makes no sense, the window opens as if it was new.
    pub fn load(engine: &Engine) -> Option<Self> {
        let saved = engine.place().ok().flatten()?;
        let place: Self = serde_json::from_slice(&saved).ok()?;
        let scale = place.screen.scale;
        (scale.is_finite() && scale > 0.0).then_some(place)
    }

    pub fn save(&self, engine: &mut Engine) -> Result<(), Error> {
        let bytes = serde_json::to_vec(self).expect("a place always encodes");
        engine.save_place(&bytes)
    }

    /// The same place with another size, all in sight on this monitor. Its middle stays where it is, if
    /// there is room for that.
    pub fn resized(self, (width, height): (u32, u32), on: &Monitor) -> Self {
        let along = |at: i32, old: u32, new: u32, frame: u32, from: i32, long: u32| {
            let new = new.min(long.saturating_sub(frame));
            let start = i64::from(at) + (i64::from(old) - i64::from(new)) / 2;
            let last = i64::from(from) + i64::from(long) - i64::from(new) - i64::from(frame);
            (start.min(last).max(i64::from(from)) as i32, new)
        };
        let (old, free, frame) = (self.window, on.free, self.frame);
        let (x, width) = along(old.x, old.width, width, frame.0, free.x, free.width);
        let (y, height) = along(old.y, old.height, height, frame.1, free.y, free.height);
        Self {
            window: Area {
                x,
                y,
                width,
                height,
            },
            ..self
        }
    }

    /// With its frame.
    pub fn outer(&self) -> Area {
        Area {
            width: self.window.width.saturating_add(self.frame.0),
            height: self.window.height.saturating_add(self.frame.1),
            ..self.window
        }
    }

    /// Where to open it with these monitors, the main one first. The same place if they can still
    /// reach it there, or else fully in sight.
    pub fn fit(self, monitors: &[Monitor]) -> Option<Self> {
        let same = monitors.iter().find(|m| m.screen == self.screen);
        if same.is_some() && self.can_be_dragged(monitors) {
            return Some(self);
        }
        let mut best = same.or(monitors.first())?;
        if same.is_none() {
            let shared = |m: &Monitor| {
                let (width, height) = self.window.shared(m.free);
                width * height
            };
            for monitor in monitors {
                if shared(monitor) > shared(best) {
                    best = monitor;
                }
            }
        }
        let (free, scale) = (best.free, best.screen.scale);
        let title = (TITLE * scale) as u32;
        let size = |size: u32, most: u32| {
            let size = f64::from(size) / self.screen.scale * scale;
            (size.round() as u32).min(most.saturating_sub(title))
        };
        let start = |at: i32, size: u32, from: i32, long: u32| {
            let last = i64::from(from) + i64::from(long) - i64::from(size) - i64::from(title);
            i64::from(at).min(last).max(i64::from(from)) as i32
        };
        let width = size(self.window.width, free.width);
        let height = size(self.window.height, free.height);
        Some(Self {
            window: Area {
                x: start(self.window.x, width, free.x, free.width),
                y: start(self.window.y, height, free.y, free.height),
                width,
                height,
            },
            screen: best.screen,
            ..self
        })
    }

    /// The same maximised window, if this is what it goes back to. `outer` has a frame like the one
    /// it had `before`.
    fn back_to(self, outer: Area, before: Self, screens: &[Screen]) -> Self {
        let frame = |size: u32| {
            let size = f64::from(size) / before.screen.scale * self.screen.scale;
            size.round() as u32
        };
        let frame = (frame(before.frame.0), frame(before.frame.1));
        let window = Area {
            width: outer.width.saturating_sub(frame.0),
            height: outer.height.saturating_sub(frame.1),
            ..outer
        };
        let shared = |screen: &Screen| {
            let (width, height) = outer.shared(screen.area);
            width * height
        };
        // It must open on the monitor that it fills.
        let on = screens.iter().max_by_key(|screen| shared(screen));
        let on = on.filter(|on| shared(on) > shared(&self.screen));
        Self {
            window: on.map_or(window, |on| moved(window, *on, self.screen)),
            frame,
            ..self
        }
    }

    fn can_be_dragged(&self, monitors: &[Monitor]) -> bool {
        let scale = self.screen.scale;
        let title = Area {
            height: (TITLE * scale) as u32,
            ..self.window
        };
        monitors.iter().any(|m| {
            let (width, height) = title.shared(m.free);
            width as f64 >= GRIP * scale && height as f64 >= TITLE * scale / 2.0
        })
    }
}

/// The same place on another screen.
fn moved(window: Area, from: Screen, to: Screen) -> Area {
    let (from, to) = (from.area, to.area);
    Area {
        x: window.x.saturating_sub(from.x).saturating_add(to.x),
        y: window.y.saturating_sub(from.y).saturating_add(to.y),
        ..window
    }
}

/// Follows the window while it is open.
#[derive(Debug, Default)]
pub struct Track {
    /// Where it last stayed.
    last: Option<Place>,
    /// Where it was seen since then.
    passing: Option<Place>,
    /// The screens at that time.
    screens: Vec<Screen>,
    /// Where it stays first is where it opened, and not a move.
    opening: bool,
    /// Something was saved before.
    saved: bool,
    unsaved: Option<Place>,
}

impl Track {
    /// It just opened here. If that is not where they left it, because a monitor is gone, what was
    /// `saved` stays, so it goes back once the monitor does. `exact` is whether the system already
    /// says for certain where it is.
    pub fn opened(&mut self, at: Option<Place>, saved: bool, exact: bool) {
        *self = Self {
            last: at,
            opening: !exact || at.is_none(),
            saved,
            unsaved: at.filter(|_| !saved),
            ..Self::default()
        };
    }

    /// It is here for now, or minimised if that is `None`. Then it keeps the place where they last
    /// saw it. If it is maximised, `back` is what it goes back to, if the system says so.
    pub fn note(&mut self, now: Option<Place>, back: Option<Area>, screens: Vec<Screen>) {
        self.screens = screens;
        let Some(mut now) = now else { return };
        if now.maximised {
            let before = self.passing.or(self.last).unwrap_or(now);
            now = match back {
                Some(outer) => now.back_to(outer, before, &self.screens),
                None => Place {
                    window: moved(before.window, before.screen, now.screen),
                    ..now
                },
            };
        }
        self.passing = Some(now);
    }

    /// It stays where it was last noted.
    pub fn settle(&mut self) {
        let Some(now) = self.passing.take() else {
            return;
        };
        // Without the frame, since that is not a move.
        let what = |place: Place| (place.window, place.maximised, place.screen);
        let last = self.last.replace(now);
        // If its monitor is gone, the system moved it, not them. Some monitors are gone as soon as
        // they are turned off.
        let theirs =
            last.is_some_and(|last| what(last) != what(now) && self.screens.contains(&last.screen));
        let new = if std::mem::take(&mut self.opening) {
            !self.saved
        } else {
            theirs
        };
        if new {
            self.unsaved = Some(now);
        }
    }

    /// What there is to save.
    pub fn take_unsaved(&mut self) -> Option<Place> {
        self.unsaved.take()
    }

    /// It could not be saved, so it stays for the next time.
    pub fn not_saved(&mut self, place: Place) {
        self.unsaved.get_or_insert(place);
    }
}
