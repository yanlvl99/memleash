// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

/// Resolved visibility state of an application's top-level windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowState {
    /// One of the application's processes owns the current foreground window,
    /// and at least one of its windows is on screen.
    Foreground,
    /// At least one non-minimized, non-cloaked window is visible behind other windows.
    BackgroundVisible,
    /// A window is minimized (`IsIconic`), whether or not it is on screen.
    Minimized,
    /// Windows exist for the process, but none are visible on screen (for example, hidden to tray or cloaked).
    Hidden,
    /// No matching top-level windows were found.
    NotFound,
}

/// Top-level titled window discovered by [`find_windows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCandidate {
    /// Owning process ID.
    pub pid: u32,
    /// Raw `HWND` value.
    pub hwnd: usize,
    /// Window title text.
    pub title: String,
    /// `true` when `IsWindowVisible` is true and
    /// [`DWMWA_CLOAKED`](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute) is `0`.
    pub on_screen: bool,
    /// `true` when `IsIconic` is true.
    pub iconic: bool,
    /// Bounding rectangle area (`width * height`) in pixels.
    pub area: i64,
}

/// Returns the PID owning the current foreground window, if any.
pub fn foreground_pid() -> Option<u32> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread_id == 0 || pid == 0 {
        None
    } else {
        Some(pid)
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

struct WindowScan<'a> {
    pids: &'a [u32],
    found: Vec<WindowCandidate>,
}

unsafe extern "system" fn enum_window_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(lparam.0 as *mut WindowScan<'_>) };
    if unsafe { !IsWindow(Some(hwnd)).as_bool() } {
        return BOOL(1);
    }

    let mut pid = 0u32;
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread_id == 0 || !scan.pids.contains(&pid) {
        return BOOL(1);
    }

    if let Ok(owner) = unsafe { GetWindow(hwnd, GW_OWNER) }
        && !owner.0.is_null()
    {
        return BOOL(1);
    }

    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
        return BOOL(1);
    }

    let title_len = unsafe { GetWindowTextLengthW(hwnd) };
    if title_len <= 0 {
        return BOOL(1);
    }

    let mut buffer = vec![0u16; title_len as usize + 1];
    let written = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if written <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buffer[..written as usize]);

    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let on_screen = visible && !is_cloaked(hwnd);
    let iconic = unsafe { IsIconic(hwnd).as_bool() };

    let mut rect = RECT::default();
    let area = if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
        let width = i64::from(rect.right - rect.left).max(0);
        let height = i64::from(rect.bottom - rect.top).max(0);
        width.saturating_mul(height)
    } else {
        0
    };

    scan.found.push(WindowCandidate {
        pid,
        hwnd: hwnd.0 as usize,
        title,
        on_screen,
        iconic,
        area,
    });

    BOOL(1)
}

/// Enumerates unowned, titled top-level windows belonging to any PID in `pids`.
///
/// Filters out owned dialogs and windows with `WS_EX_TOOLWINDOW` or `WS_EX_NOACTIVATE`.
pub fn find_windows(pids: &[u32]) -> Vec<WindowCandidate> {
    if pids.is_empty() {
        return Vec::new();
    }
    let mut scan = WindowScan {
        pids,
        found: Vec::new(),
    };
    let _ = unsafe { EnumWindows(Some(enum_window_callback), LPARAM((&raw mut scan) as isize)) };
    scan.found
}

/// The window that best represents the application: the largest one on
/// screen, then the largest minimized one, then the largest remaining one.
fn largest_window<'a>(candidates: &[&'a WindowCandidate]) -> Option<&'a WindowCandidate> {
    candidates
        .iter()
        .copied()
        .filter(|w| w.on_screen && !w.iconic)
        .max_by_key(|w| w.area)
        .or_else(|| {
            candidates
                .iter()
                .copied()
                .filter(|w| w.iconic)
                .max_by_key(|w| w.area)
        })
        .or_else(|| candidates.iter().copied().max_by_key(|w| w.area))
}

/// Derives a [`WindowState`] and representative window from `candidates` and `is_foreground`.
///
/// [`WindowState::Foreground`] additionally requires a window on screen: after
/// a tray hide the shell can hand focus to a leftover window of the same
/// process, and trusting the process id alone would keep reporting
/// foreground. [`WindowState::Minimized`] accepts an iconic window that is
/// off screen; a tray-hidden window is not iconic and classifies as
/// [`WindowState::Hidden`].
pub fn classify_windows(
    candidates: &[WindowCandidate],
    is_foreground: bool,
) -> (WindowState, Option<&WindowCandidate>) {
    let refs: Vec<&WindowCandidate> = candidates.iter().collect();
    classify_refs(&refs, is_foreground)
}

fn classify_refs<'a>(
    candidates: &[&'a WindowCandidate],
    is_foreground: bool,
) -> (WindowState, Option<&'a WindowCandidate>) {
    if candidates.is_empty() {
        return (WindowState::NotFound, None);
    }
    let rep = largest_window(candidates);
    if is_foreground && candidates.iter().any(|w| w.on_screen) {
        return (WindowState::Foreground, rep);
    }
    if candidates.iter().any(|w| w.on_screen && !w.iconic) {
        return (WindowState::BackgroundVisible, rep);
    }
    if candidates.iter().any(|w| w.iconic) {
        return (WindowState::Minimized, rep);
    }
    (WindowState::Hidden, rep)
}

/// Checks foreground ownership and enumerates `pids` to return the live [`WindowState`]
/// and its representative [`WindowCandidate`].
///
/// `filter` drops candidates the caller does not count as real windows
/// (for example, support surfaces with a tiny area). When any surviving
/// candidate belongs to a PID in `main_pids`, only those candidates decide
/// the state: helper processes can own titled windows too, but the main
/// process's window is the one that represents the app — an orphan helper
/// left visible must not mask a main window hidden to the tray. Pass the
/// principal PIDs (see `ScannedProcess::is_main` in the root crate), not
/// tree roots. Candidates are sorted by `(pid, hwnd)` first, so the
/// representative pick is deterministic between calls. Only the state and
/// representative come back; the candidate pool behind them is not
/// returned, so callers logging pool evidence re-enumerate with
/// [`find_windows`].
pub fn window_state(
    pids: &[u32],
    main_pids: &[u32],
    filter: impl Fn(&WindowCandidate) -> bool,
) -> (WindowState, Option<WindowCandidate>) {
    let is_foreground = foreground_pid().is_some_and(|fg| pids.contains(&fg));
    let candidates = prepare_candidates(find_windows(pids), filter);
    let (state, rep) = classify_candidates(&candidates, main_pids, is_foreground);
    (state, rep.cloned())
}

/// Applies the caller's `filter` and sorts by `(pid, hwnd)`, so the
/// representative pick does not depend on enumeration order.
fn prepare_candidates(
    candidates: Vec<WindowCandidate>,
    filter: impl Fn(&WindowCandidate) -> bool,
) -> Vec<WindowCandidate> {
    let mut candidates: Vec<WindowCandidate> =
        candidates.into_iter().filter(|w| filter(w)).collect();
    candidates.sort_by_key(|w| (w.pid, w.hwnd));
    candidates
}

/// [`classify_windows`] over the main-owned candidates when there are any,
/// otherwise over all of them.
fn classify_candidates<'a>(
    candidates: &'a [WindowCandidate],
    main_pids: &[u32],
    is_foreground: bool,
) -> (WindowState, Option<&'a WindowCandidate>) {
    let preferred: Vec<&WindowCandidate> = candidates
        .iter()
        .filter(|w| main_pids.contains(&w.pid))
        .collect();
    if preferred.is_empty() {
        let refs: Vec<&WindowCandidate> = candidates.iter().collect();
        classify_refs(&refs, is_foreground)
    } else {
        classify_refs(&preferred, is_foreground)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: usize, on_screen: bool, iconic: bool, area: i64) -> WindowCandidate {
        WindowCandidate {
            pid: 1,
            hwnd,
            title: "App".to_string(),
            on_screen,
            iconic,
            area,
        }
    }

    #[test]
    fn classify_windows_covers_all_states() {
        assert_eq!(classify_windows(&[], false), (WindowState::NotFound, None));

        let visible = [win(1, false, false, 0), win(2, true, false, 800_000)];
        let (state, rep) = classify_windows(&visible, true);
        assert_eq!(state, WindowState::Foreground);
        assert_eq!(rep.map(|w| w.hwnd), Some(2));

        let (state, rep) = classify_windows(&visible, false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(2));

        let minimized = [win(3, true, true, 0)];
        assert_eq!(
            classify_windows(&minimized, false).0,
            WindowState::Minimized
        );

        // Focus alone is not foreground when nothing is on screen: a
        // leftover window can hold focus after a tray hide.
        let leftover_focus = [win(5, false, false, 1_920_000)];
        assert_eq!(
            classify_windows(&leftover_focus, true).0,
            WindowState::Hidden
        );

        // Any window on screen satisfies the foreground requirement, even
        // a minimized one next to a hidden main window.
        let iconic_on_screen = [win(6, false, false, 1_920_000), win(7, true, true, 0)];
        assert_eq!(
            classify_windows(&iconic_on_screen, true).0,
            WindowState::Foreground
        );

        // The representative window is the largest visible one, not a
        // larger hidden one; minimized picks the largest iconic one.
        let mixed = [win(8, false, false, 9_000), win(9, true, false, 100)];
        let (state, rep) = classify_windows(&mixed, false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(9));
        let minimized_pair = [win(10, false, true, 100), win(11, false, true, 9_000)];
        let (state, rep) = classify_windows(&minimized_pair, false);
        assert_eq!(state, WindowState::Minimized);
        assert_eq!(rep.map(|w| w.hwnd), Some(11));

        // An iconic window counts as minimized even off screen.
        let iconic_off_screen = [win(4, false, true, 0)];
        assert_eq!(
            classify_windows(&iconic_off_screen, false).0,
            WindowState::Minimized
        );

        // On screen and not iconic is visible even with zero area: no
        // area floor in the rule.
        let zero_area_visible = [win(12, true, false, 0)];
        assert_eq!(
            classify_windows(&zero_area_visible, false).0,
            WindowState::BackgroundVisible
        );

        // A small visible window represents the app over a larger
        // minimized one.
        let visible_and_minimized = [win(13, true, false, 100), win(14, false, true, 9_000)];
        let (state, rep) = classify_windows(&visible_and_minimized, false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(13));

        // A small minimized window represents the app over a larger
        // hidden non-iconic one.
        let minimized_and_hidden = [win(15, false, true, 100), win(16, false, false, 9_000)];
        let (state, rep) = classify_windows(&minimized_and_hidden, false);
        assert_eq!(state, WindowState::Minimized);
        assert_eq!(rep.map(|w| w.hwnd), Some(15));

        // Between visible windows, the largest one represents the app.
        let visible_pair = [win(17, true, false, 100), win(18, true, false, 9_000)];
        let (state, rep) = classify_windows(&visible_pair, false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(18));

        // With only hidden windows, the largest one still represents
        // the app.
        let hidden_pair = [win(19, false, false, 100), win(20, false, false, 9_000)];
        let (state, rep) = classify_windows(&hidden_pair, false);
        assert_eq!(state, WindowState::Hidden);
        assert_eq!(rep.map(|w| w.hwnd), Some(20));

        // A small visible window represents the app over a larger
        // minimized one that is still on screen.
        let visible_and_iconic_on_screen = [win(21, true, false, 100), win(22, true, true, 9_000)];
        let (state, rep) = classify_windows(&visible_and_iconic_on_screen, false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(21));
    }

    #[test]
    fn main_candidates_decide_window_state_over_helpers() {
        let mut helper_visible = win(30, true, false, 9_000);
        helper_visible.pid = 2;
        let mut main_hidden = win(31, false, false, 100);
        main_hidden.pid = 1;
        let candidates = [helper_visible, main_hidden];

        // The main window hidden to the tray decides: an orphan helper
        // left visible does not mask it.
        let (state, rep) = classify_candidates(&candidates, &[1], false);
        assert_eq!(state, WindowState::Hidden);
        assert_eq!(rep.map(|w| w.hwnd), Some(31));

        // No main candidate: every candidate counts again.
        let (state, rep) = classify_candidates(&candidates, &[99], false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(30));

        // Main visible over helper minimized: main still represents.
        let mut main_visible = win(32, true, false, 100);
        main_visible.pid = 1;
        let mut helper_minimized = win(33, false, true, 9_000);
        helper_minimized.pid = 2;
        let candidates = [helper_minimized, main_visible];
        let (state, rep) = classify_candidates(&candidates, &[1], false);
        assert_eq!(state, WindowState::BackgroundVisible);
        assert_eq!(rep.map(|w| w.hwnd), Some(32));
    }

    #[test]
    fn prepare_candidates_filters_and_orders_deterministically() {
        // Equal areas: the representative is decided by the (pid, hwnd)
        // order alone, so both enumeration orders must pick the same one.
        let mut a = win(42, true, false, 1_000);
        a.pid = 2;
        let mut b = win(7, true, false, 1_000);
        b.pid = 1;
        let mut tiny = win(9, true, false, 100);
        tiny.pid = 1;

        for input in [
            vec![a.clone(), tiny.clone(), b.clone()],
            vec![b.clone(), tiny.clone(), a.clone()],
        ] {
            let prepared = prepare_candidates(input, |w| w.area >= 256);
            assert_eq!(
                prepared.iter().map(|w| w.hwnd).collect::<Vec<_>>(),
                [7, 42],
                "filter drops the tiny window, order is (pid, hwnd)"
            );
            let (state, rep) = classify_candidates(&prepared, &[], false);
            assert_eq!(state, WindowState::BackgroundVisible);
            assert_eq!(rep.map(|w| w.hwnd), Some(42));
        }

        // A filter rejecting everything leaves no candidates at all.
        assert!(prepare_candidates(vec![a, b], |_| false).is_empty());
    }

    struct TestWindow(HWND);

    impl TestWindow {
        fn new(title: windows::core::PCWSTR) -> Self {
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
            };
            use windows::core::w;

            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    title,
                    WS_OVERLAPPEDWINDOW,
                    100,
                    100,
                    320,
                    240,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("CreateWindowExW");
            Self(hwnd)
        }

        fn hwnd_usize(&self) -> usize {
            self.0.0 as usize
        }

        fn show(&self, cmd: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD) {
            use windows::Win32::UI::WindowsAndMessaging::ShowWindow;
            let _ = unsafe { ShowWindow(self.0, cmd) };
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn live_window_transitions_visible_minimized_hidden_and_not_found() {
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_MINIMIZE, SW_SHOWNOACTIVATE};
        use windows::core::w;

        let pid = std::process::id();
        assert_eq!(
            window_state(&[pid], &[pid], |_| true).0,
            WindowState::NotFound
        );

        let window = TestWindow::new(w!("memleash-test-window"));
        let hwnd = window.hwnd_usize();

        window.show(SW_SHOWNOACTIVATE);
        let found = find_windows(&[pid]);
        let cand = found
            .iter()
            .find(|c| c.hwnd == hwnd)
            .expect("visible window should be enumerated");
        assert_eq!(cand.title, "memleash-test-window");
        assert!(cand.on_screen);
        assert!(!cand.iconic);
        assert!(cand.area > 0);
        assert!(matches!(
            window_state(&[pid], &[pid], |_| true).0,
            WindowState::BackgroundVisible | WindowState::Foreground
        ));
        // The caller's filter is honored live: rejecting every candidate
        // reads as not found, an area floor keeps the real window.
        assert_eq!(
            window_state(&[pid], &[pid], |_| false).0,
            WindowState::NotFound
        );
        assert!(matches!(
            window_state(&[pid], &[pid], |w| w.area >= 256).0,
            WindowState::BackgroundVisible | WindowState::Foreground
        ));

        window.show(SW_MINIMIZE);
        let found = find_windows(&[pid]);
        let cand = found
            .iter()
            .find(|c| c.hwnd == hwnd)
            .expect("minimized window should be enumerated");
        assert!(cand.on_screen);
        assert!(cand.iconic);
        assert_eq!(classify_windows(&found, false).0, WindowState::Minimized);

        // Hiding a visible window mirrors tray-hidden apps.
        window.show(SW_SHOWNOACTIVATE);
        window.show(SW_HIDE);
        let found = find_windows(&[pid]);
        let cand = found
            .iter()
            .find(|c| c.hwnd == hwnd)
            .expect("hidden window should still be enumerated");
        assert!(!cand.on_screen);
        assert!(!cand.iconic);
        assert_eq!(
            window_state(&[pid], &[pid], |_| true).0,
            WindowState::Hidden
        );

        drop(window);
        let after_drop = find_windows(&[pid]);
        assert!(!after_drop.iter().any(|c| c.hwnd == hwnd));
        assert_eq!(
            window_state(&[pid], &[pid], |_| true).0,
            WindowState::NotFound
        );
    }
}
