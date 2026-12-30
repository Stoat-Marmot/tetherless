//! Asks Windows what nothing else can tell us about our window.
//!
//! Which window is in front: the page in our window cannot tell. Windows can say that it has the
//! keyboard while it is behind another window or minimised.
//!
//! Where a maximised window goes back to: only Windows knows what it was before someone
//! dragged it to the top of the screen.
#![cfg(windows)]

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

#[cfg(test)]
mod tests {
    /// `0` stands for no window.
    #[test]
    fn no_window_is_never_in_front() {
        assert!(!super::in_front(0));
    }

    #[test]
    fn no_window_goes_back_to_nothing() {
        assert_eq!(super::goes_back_to(0), None);
    }
}
