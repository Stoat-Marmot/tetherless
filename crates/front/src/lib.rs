//! Asks Windows which window is in front. The page in our window cannot tell: Windows can say that it
//! has the keyboard while it is behind another window or minimised.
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

#[cfg(test)]
mod tests {
    /// `0` stands for no window.
    #[test]
    fn no_window_is_never_in_front() {
        assert!(!super::in_front(0));
    }
}
