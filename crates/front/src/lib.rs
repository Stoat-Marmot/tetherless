//! Asks Windows what nothing else can tell us about our window, and moves it in ways nothing else can.
//!
//! Which window is in front: the page in our window cannot tell. Windows can say that it has the
//! keyboard while it is behind another window or minimised.
//!
//! Where a maximised window goes back to: only Windows knows what it was before someone
//! dragged it to the top of the screen.
//!
//! As the small window grows to the whole one:
//! - Its place and size change in one go. In two, the screen sometimes shows only the first, and it
//!   trembles.
//! - It becomes maximised, and learns what to go back to, in one go. Otherwise it has to stop there first.
//! - Windows does not play its own animation for it meanwhile. That would start again from the small one.
//!
//! As the app starts, the page is drawn before anyone sees the window.
//!
//! Bringing the window to the front: Tauri presses the Alt key for them if Windows refuses. Nothing of ours
//! may press keys on someone's PC.
#![cfg(windows)]

use windows::Win32::Graphics::Dwm;

/// Whether this window is the one they are using.
#[must_use]
#[allow(unsafe_code)]
pub fn in_front(window: isize) -> bool {
    // SAFETY: it takes nothing, and only returns a number that names a window. We compare it, and
    // never use it to reach that window.
    let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    // There is none while they change windows, or while the PC is locked.
    !front.is_invalid() && front.0 as isize == window
}

/// Brings a window that is shown to the front, with the keyboard. Windows refuses if they did not just do
/// something in this app, unless whoever they did it in allowed it. Then the button in the taskbar flashes.
#[allow(unsafe_code)]
pub fn bring_to_front(window: isize) -> bool {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};
    // SAFETY: it only takes a number. If that names no window, it fails.
    unsafe { SetForegroundWindow(HWND(window as *mut _)) }.as_bool()
}

/// Lets this program come to the front, until they press or click something. They just opened this copy of
/// the app, and the one that already runs should show its window instead.
#[allow(unsafe_code)]
pub fn let_in_front(program: u32) {
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    // That would be every program.
    if program == ASFW_ANY {
        return;
    }
    // SAFETY: it only takes a number. If we may not allow it, or that names no program, it fails, and the
    // window only flashes.
    let _ = unsafe { AllowSetForegroundWindow(program) };
}

/// What a window goes back to when it is no longer maximised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Back {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Not for a window that is minimised or fills half a screen. It gets an older place then.
///
/// `left` and `top` do not count a taskbar on that side of the monitor.
#[must_use]
#[allow(unsafe_code)]
pub fn goes_back_to(window: isize) -> Option<Back> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT},
    };
    let mut found = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: Windows only writes to `found`, which has the size that it says and outlives the call.
    // If the number names no window, it fails.
    unsafe { GetWindowPlacement(HWND(window as *mut _), &mut found) }.ok()?;
    let at = found.rcNormalPosition;
    Some(Back {
        left: at.left,
        top: at.top,
        right: at.right,
        bottom: at.bottom,
    })
}

/// Moves the window and changes its size, frame included. It stays in front or behind, as it was.
#[must_use]
#[allow(unsafe_code)]
pub fn put(window: isize, to: Back) -> bool {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowPos},
    };
    let (width, height) = (to.right - to.left, to.bottom - to.top);
    let how = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER;
    // SAFETY: it only takes numbers. If the first names no window, it fails.
    unsafe {
        SetWindowPos(
            HWND(window as *mut _),
            None,
            to.left,
            to.top,
            width,
            height,
            how,
        )
    }
    .is_ok()
}

/// Maximises the window. `back` is what it goes back to, counted as in `goes_back_to`.
#[must_use]
#[allow(unsafe_code)]
pub fn maximise(window: isize, back: Back) -> bool {
    use windows::Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::{SW_MAXIMIZE, SetWindowPlacement, WINDOWPLACEMENT},
    };
    let to = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        showCmd: SW_MAXIMIZE.0 as u32,
        rcNormalPosition: RECT {
            left: back.left,
            top: back.top,
            right: back.right,
            bottom: back.bottom,
        },
        ..Default::default()
    };
    // SAFETY: Windows only reads `to`, which has the size that it says and outlives the call. If the
    // number names no window, it fails.
    unsafe { SetWindowPlacement(HWND(window as *mut _), &to) }.is_ok()
}

/// Windows plays no animation of its own for this window until this is dropped.
#[derive(Debug)]
pub struct Still(isize);

impl Still {
    #[must_use]
    pub fn new(window: isize) -> Self {
        no_animation(window, true);
        Self(window)
    }
}

impl Drop for Still {
    fn drop(&mut self) {
        no_animation(self.0, false);
    }
}

/// If it fails, the window only looks less smooth.
fn no_animation(window: isize, off: bool) {
    let _ = set(window, Dwm::DWMWA_TRANSITIONS_FORCEDISABLED, off);
}

/// Keeps a window that is shown from being seen, until it is uncovered. Its page is drawn meanwhile, which
/// does not happen while it is hidden.
///
/// Gives whether Windows did it. If not, the window stays as it was.
pub fn cover(window: isize, is: bool) -> bool {
    set(window, Dwm::DWMWA_CLOAK, is).is_ok()
}

#[allow(unsafe_code)]
fn set(window: isize, what: Dwm::DWMWINDOWATTRIBUTE, on: bool) -> windows::core::Result<()> {
    let on = i32::from(on);
    // SAFETY: both of these take a number of this size. Windows only reads `on`, which has the size that we say and outlives the call. If the
    // number names no window, it fails.
    unsafe {
        Dwm::DwmSetWindowAttribute(
            windows::Win32::Foundation::HWND(window as *mut _),
            what,
            (&raw const on).cast(),
            size_of::<i32>() as u32,
        )
    }
}

#[cfg(test)]
mod tests {
    /// `0` stands for no window.
    #[test]
    fn no_window_is_never_in_front() {
        assert!(!super::in_front(0));
        assert!(!super::bring_to_front(0));
    }

    #[test]
    fn no_window_goes_back_to_nothing() {
        assert_eq!(super::goes_back_to(0), None);
    }

    #[test]
    fn no_window_cannot_be_moved() {
        let to = super::Back {
            left: 10,
            top: 10,
            right: 500,
            bottom: 400,
        };
        assert!(!super::put(0, to));
        assert!(!super::maximise(0, to));
        drop(super::Still::new(0));
        assert!(!super::cover(0, true));
    }
}
