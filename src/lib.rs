// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

//! Windows process [working-set](https://learn.microsoft.com/en-us/windows/win32/procthread/process-working-set)
//! management by application profile.
//!
//! Re-exports [`memleash_profiles`] and [`memleash_win32`], and adds [`scan`] plus batch actions
//! on [`AppSnapshot`].

use std::collections::HashSet;

pub use memleash_profiles as profiles;
pub use memleash_win32 as win32;

pub use memleash_profiles::{
    AppProfile, AppProfileBuilder, Classification, MatchRule, RoleConfig, SubLabelRule,
};
pub use memleash_win32::{
    Error, MemoryAvailability, MemoryWatcher, PinOutcome, PinTrim, ProcessDiscovery, ProcessId,
    ProcessInfo, ProcessMetrics, Result, SystemMemory, WindowCandidate, WindowState,
    active_audio_pids, cap, command_line, empty_working_set, find_by_name, find_windows,
    foreground_pid, image_path, inspect, pin_working_set, release, set_working_set_limits,
    system_memory, terminate, window_state, working_set_mb,
};

/// A single running process classified against an [`AppProfile`] during [`scan`].
#[derive(Debug, Clone)]
pub struct ScannedProcess {
    /// Basic process metadata (PID, creation timestamp, parent PID, executable name).
    pub info: ProcessInfo,
    /// Remote command line read from the PEB, or `None` if reading it failed (for example, access denied).
    pub command_line: Option<String>,
    /// Matched role name.
    pub role: String,
    /// Optional sub-label extracted from `command_line`.
    pub sub_label: Option<String>,
    /// Stable PID-free identity (`"{role}:{sub_label}"` or `role`).
    pub identity: String,
    /// Limits and management policy for the matched role, or `None` for a
    /// classification-only profile. Batch actions skip `None`.
    pub config: Option<RoleConfig>,
    /// Point-in-time working-set, page-fault, and CPU counters, or `None` if inspection failed.
    pub metrics: Option<ProcessMetrics>,
    /// `true` if this PID currently owns the foreground window.
    pub is_foreground: bool,
    /// `true` if this PID currently owns an active WASAPI audio session.
    pub is_audio: bool,
    /// `true` if this process's parent is not among the discovered
    /// processes: a root of the application's process tree. Not the same
    /// as [`ScannedProcess::is_main`]: an orphan helper whose parent is
    /// gone is a tree root without being the principal.
    pub is_root: bool,
    /// `true` if this is the principal process: its command line carries
    /// no `--type` switch (see `Classification::is_main`). This is the
    /// set to pass as `main_pids` to [`window_state`].
    pub is_main: bool,
}

/// Summary returned by [`AppSnapshot`] batch actions (`cap_all`, `empty_all`, `release_all`).
#[must_use = "batch actions may have per-process failures; inspect the report"]
#[derive(Debug, Default)]
pub struct ActionReport {
    /// Number of managed processes where the Win32 call succeeded.
    pub succeeded: usize,
    /// Number of processes skipped because `config.managed` is `false`.
    pub skipped: usize,
    /// Per-process errors as `(pid, Error)`. A failure on one PID does not abort the remaining processes.
    pub failures: Vec<(u32, Error)>,
}

/// Snapshot of a target application's processes, window state, and active audio sessions returned by [`scan`].
#[derive(Debug, Clone)]
pub struct AppSnapshot {
    /// Target executable name from the profile.
    pub exe_name: String,
    /// Resolved top-level window state across all discovered PIDs.
    pub window_state: WindowState,
    /// Representative window chosen by [`window_state`], if any.
    pub window: Option<WindowCandidate>,
    /// PIDs currently owning an active WASAPI audio session (empty if none or if WASAPI failed).
    pub active_audio_pids: HashSet<u32>,
    /// `true` if [`active_audio_pids`] succeeded; `false` if WASAPI enumeration failed.
    pub audio_available: bool,
    /// Discovered and classified processes.
    pub processes: Vec<ScannedProcess>,
    /// Matching processes skipped during discovery because their identity could not be
    /// read (exited mid-scan or denied `PROCESS_QUERY_INFORMATION`). Zero means discovery
    /// was complete; `processes` empty with `skipped_processes > 0` means the app may be
    /// running but unreadable, unlike both zero, which means it is not running. Per-process
    /// read failures after discovery stay visible as `command_line`/`metrics` being `None`.
    pub skipped_processes: usize,
}

impl ActionReport {
    /// Returns `true` when `failures` is empty.
    pub fn is_ok(&self) -> bool {
        self.failures.is_empty()
    }
}

impl AppSnapshot {
    fn run_for_managed<F>(&self, mut action: F) -> ActionReport
    where
        F: FnMut(&ScannedProcess) -> Result<()>,
    {
        let mut report = ActionReport::default();
        for proc in &self.processes {
            if !proc.config.is_some_and(|config| config.managed) {
                report.skipped += 1;
                continue;
            }
            match action(proc) {
                Ok(()) => report.succeeded += 1,
                Err(err) => report.failures.push((proc.info.id.pid, err)),
            }
        }
        report
    }

    /// Applies [`cap`] with the role config's `initial_mb` to every managed process in the snapshot.
    /// Processes without a config (classification-only profile) are skipped.
    ///
    /// When `trim` is `true`, calls [`empty_working_set`] right after capping each process.
    pub fn cap_all(&self, trim: bool) -> ActionReport {
        self.run_for_managed(|proc| {
            let config = proc.config.expect("managed processes carry a config");
            cap(proc.info.id, config.initial_mb)?;
            if trim {
                empty_working_set(proc.info.id)?;
            }
            Ok(())
        })
    }

    /// Calls [`empty_working_set`] on every managed process in the snapshot.
    pub fn empty_all(&self) -> ActionReport {
        self.run_for_managed(|proc| empty_working_set(proc.info.id))
    }

    /// Calls [`release`] on every managed process in the snapshot, restoring Windows default soft limits
    /// (50 / 345 pages per [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex)).
    pub fn release_all(&self) -> ActionReport {
        self.run_for_managed(|proc| release(proc.info.id))
    }
}

/// PIDs in the tree rooted at `root_pid` (the root itself included), given
/// `(pid, parent_pid)` pairs for the discovered processes. Processes from
/// other trees — orphan helpers whose root is gone — are excluded.
pub fn descendant_pids(
    processes: impl IntoIterator<Item = (u32, u32)>,
    root_pid: u32,
) -> HashSet<u32> {
    let processes: Vec<(u32, u32)> = processes.into_iter().collect();
    let mut ids = HashSet::from([root_pid]);
    loop {
        let before = ids.len();
        for &(pid, parent_pid) in &processes {
            if ids.contains(&parent_pid) {
                ids.insert(pid);
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}

/// Discovers running processes matching `profile.exe_name()`, classifies each one, and captures
/// window state, active audio sessions, and per-process metrics.
///
/// Per-process `command_line` and `inspect` errors are stored as `None` on each [`ScannedProcess`],
/// and WASAPI errors set `audio_available = false` instead of failing the whole scan.
///
/// # Errors
///
/// Returns [`Error::Win32`] if [`find_by_name`] cannot take or walk the process snapshot.
/// A partial discovery is not an error: unreadable matching processes are counted in
/// [`AppSnapshot::skipped_processes`] for the caller to judge.
pub fn scan(profile: &AppProfile) -> Result<AppSnapshot> {
    let discovery = find_by_name(profile.exe_name())?;
    Ok(scan_discovery(profile, discovery))
}

fn scan_discovery(profile: &AppProfile, discovery: ProcessDiscovery) -> AppSnapshot {
    let skipped_processes = discovery.skipped;
    let raw_processes = discovery.processes;
    let (audio_pids, audio_available) = match active_audio_pids() {
        Ok(pids) => (pids, true),
        Err(_) => (HashSet::new(), false),
    };
    let fg = foreground_pid();

    let pid_set: HashSet<u32> = raw_processes.iter().map(|p| p.id.pid).collect();

    let mut processes = Vec::with_capacity(raw_processes.len());
    for info in raw_processes {
        let is_root = !pid_set.contains(&info.parent_pid);
        let is_audio = audio_pids.contains(&info.id.pid);
        let is_foreground = fg == Some(info.id.pid);
        let cmd = command_line(info.id).ok();
        let class = profile.classify(cmd.as_deref().unwrap_or(""), is_root, is_audio);
        let metrics = inspect(info.id).ok();

        processes.push(ScannedProcess {
            info,
            command_line: cmd,
            role: class.role.to_string(),
            sub_label: class.sub_label,
            identity: class.identity,
            config: class.config.copied(),
            metrics,
            is_foreground,
            is_audio,
            is_root,
            is_main: class.is_main,
        });
    }

    // The principal's window decides the state, not a tree root's: an
    // orphan helper left visible must not mask a main hidden to the tray.
    let pid_list: Vec<u32> = processes.iter().map(|p| p.info.id.pid).collect();
    let main_pids: Vec<u32> = processes
        .iter()
        .filter(|p| p.is_main)
        .map(|p| p.info.id.pid)
        .collect();
    let (win_state, main_window) = window_state(&pid_list, &main_pids, |_| true);

    AppSnapshot {
        exe_name: profile.exe_name().to_string(),
        window_state: win_state,
        window: main_window,
        active_audio_pids: audio_pids,
        audio_available,
        processes,
        skipped_processes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_scanned(id: ProcessId, config: RoleConfig) -> ScannedProcess {
        ScannedProcess {
            info: ProcessInfo {
                id,
                parent_pid: 0,
                exe_name: "test.exe".to_string(),
            },
            command_line: None,
            role: "Main".to_string(),
            sub_label: None,
            identity: "Main".to_string(),
            config: Some(config),
            metrics: None,
            is_foreground: false,
            is_audio: false,
            is_root: false,
            is_main: false,
        }
    }

    #[test]
    fn action_report_is_ok_reflects_failures() {
        let mut report = ActionReport::default();
        assert!(report.is_ok());

        report.failures.push((1, Error::InvalidLimit(0)));
        assert!(!report.is_ok());
    }

    #[test]
    fn snapshot_actions_skip_unmanaged_and_continue_after_failure() {
        let me = ProcessId::from_pid(std::process::id()).expect("current ProcessId");
        let stale = ProcessId {
            pid: me.pid,
            creation_time: 0,
        };

        let snap = AppSnapshot {
            exe_name: "test.exe".to_string(),
            window_state: WindowState::NotFound,
            window: None,
            active_audio_pids: HashSet::new(),
            audio_available: true,
            processes: vec![
                fake_scanned(me, RoleConfig::new(4, 32).unmanaged()),
                fake_scanned(stale, RoleConfig::new(4, 32)),
                fake_scanned(me, RoleConfig::new(4, 32)),
            ],
            skipped_processes: 0,
        };

        let report = snap.empty_all();
        assert_eq!(report.skipped, 1);
        assert_eq!(report.succeeded, 1);
        assert_eq!(report.failures.len(), 1);
        assert!(matches!(report.failures[0].1, Error::PidReused { .. }));
        assert!(!report.is_ok());
    }

    #[test]
    fn snapshot_actions_skip_processes_without_config() {
        let me = ProcessId::from_pid(std::process::id()).expect("current ProcessId");
        let mut classified = fake_scanned(me, RoleConfig::new(4, 32));
        classified.config = None;
        let snap = AppSnapshot {
            exe_name: "test.exe".to_string(),
            window_state: WindowState::NotFound,
            window: None,
            active_audio_pids: HashSet::new(),
            audio_available: true,
            processes: vec![classified],
            skipped_processes: 0,
        };

        for report in [snap.cap_all(true), snap.empty_all(), snap.release_all()] {
            assert_eq!(report.skipped, 1);
            assert_eq!(report.succeeded, 0);
            assert!(report.is_ok());
        }
    }

    #[test]
    fn scan_finds_current_process_and_handles_missing_exe() {
        let exe = std::env::current_exe().expect("current_exe");
        let name = exe
            .file_name()
            .expect("exe file name")
            .to_string_lossy()
            .into_owned();
        let current_pid = std::process::id();

        let profile = AppProfile::single(name, RoleConfig::new(4, 32));
        let snap = scan(&profile).expect("scan current exe");
        let current = snap
            .processes
            .iter()
            .find(|p| p.info.id.pid == current_pid)
            .expect("current PID in snapshot");
        assert_eq!(current.identity, "Main");
        assert!(current.is_root, "test process parent is outside the scan");
        assert!(current.command_line.is_some());
        assert!(current.metrics.is_some());
        assert_eq!(snap.skipped_processes, 0);

        let missing_profile =
            AppProfile::single("__memleash_nonexistent__.exe", RoleConfig::new(4, 32));
        let missing = scan(&missing_profile).expect("scan missing exe");
        assert!(missing.processes.is_empty());
        assert_eq!(missing.skipped_processes, 0);
        assert_eq!(missing.window_state, WindowState::NotFound);
    }

    #[test]
    fn scan_discovery_carries_skipped_count_into_snapshot() {
        let profile = AppProfile::single("spotify.exe", RoleConfig::new(4, 32));
        let discovery = ProcessDiscovery {
            processes: Vec::new(),
            skipped: 2,
        };

        let snap = scan_discovery(&profile, discovery);

        assert!(snap.processes.is_empty());
        assert_eq!(snap.skipped_processes, 2);
    }

    #[test]
    fn scan_discovery_marks_tree_root_and_main() {
        let me = ProcessId::from_pid(std::process::id()).expect("current ProcessId");
        let exe_name = std::env::current_exe()
            .expect("current_exe")
            .file_name()
            .expect("exe file name")
            .to_string_lossy()
            .into_owned();
        let profile = AppProfile::single(exe_name.clone(), RoleConfig::new(4, 32));
        // Same live process twice: once with its parent inside the
        // discovery, once with the parent outside it.
        let discovery = ProcessDiscovery {
            processes: vec![
                ProcessInfo {
                    id: me,
                    parent_pid: me.pid,
                    exe_name: exe_name.clone(),
                },
                ProcessInfo {
                    id: me,
                    parent_pid: u32::MAX,
                    exe_name,
                },
            ],
            skipped: 0,
        };

        let snap = scan_discovery(&profile, discovery);

        let child = snap
            .processes
            .iter()
            .find(|p| p.info.parent_pid == me.pid)
            .expect("entry with parent inside");
        assert!(!child.is_root, "parent inside the discovery is not a root");
        let root = snap
            .processes
            .iter()
            .find(|p| p.info.parent_pid == u32::MAX)
            .expect("entry with parent outside");
        assert!(root.is_root);
        // The test binary's command line carries no `--type` switch.
        assert!(child.is_main && root.is_main);
    }

    #[test]
    fn descendant_pids_walks_only_the_root_tree() {
        // 1 -> 2 -> 4, 1 -> 3; 9 -> 10 is an orphan tree.
        let processes = [(1, 0), (2, 1), (3, 1), (4, 2), (9, 0), (10, 9)];
        assert_eq!(descendant_pids(processes, 1), HashSet::from([1, 2, 3, 4]));
        assert_eq!(descendant_pids(processes, 9), HashSet::from([9, 10]));
        assert_eq!(descendant_pids(processes, 4), HashSet::from([4]));
        // Unknown root still yields just itself, like the manual walk did.
        assert_eq!(descendant_pids(processes, 77), HashSet::from([77]));
    }

    #[test]
    fn snapshot_cap_all_and_release_all_enforce_and_restore_limits() {
        let me = ProcessId::from_pid(std::process::id()).expect("current ProcessId");
        let mut buf = vec![1u8; win32::utils::mb_to_bytes(48)];

        let touch_all = |data: &mut [u8], val: u8| {
            for b in data.iter_mut().step_by(4096) {
                *b = val;
            }
            std::hint::black_box(data);
        };

        let snap = AppSnapshot {
            exe_name: "test.exe".to_string(),
            window_state: WindowState::BackgroundVisible,
            window: None,
            active_audio_pids: HashSet::new(),
            audio_available: true,
            processes: vec![
                fake_scanned(me, RoleConfig::new(4, 32).unmanaged()),
                fake_scanned(me, RoleConfig::new(4, 32).with_initial_mb(16)),
            ],
            skipped_processes: 0,
        };

        touch_all(&mut buf, 1);
        let cap_report = snap.cap_all(true);
        touch_all(&mut buf, 2);
        let while_capped = working_set_mb(me).expect("ws while capped");

        let release_report = snap.release_all();
        touch_all(&mut buf, 3);
        let after_release = working_set_mb(me).expect("ws after release");

        drop(buf);

        assert!(cap_report.is_ok());
        assert_eq!(cap_report.succeeded, 1);
        assert_eq!(cap_report.skipped, 1);
        assert!(
            while_capped <= 22.0,
            "expected cap_all(true) with initial_mb=16 to hold, got {while_capped:.2} MB"
        );

        assert!(release_report.is_ok());
        assert_eq!(release_report.succeeded, 1);
        assert_eq!(release_report.skipped, 1);
        assert!(
            after_release >= 35.0 && after_release > while_capped + 15.0,
            "expected release_all() to allow expansion: capped={while_capped:.2} MB, released={after_release:.2} MB"
        );
    }
}
