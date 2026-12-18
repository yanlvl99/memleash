// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

use crate::error::{Error, Result};
use crate::process::ProcessId;
use crate::utils::wide_to_string;
use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::core::HRESULT;

struct SnapshotHandle(HANDLE);

impl Drop for SnapshotHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Basic metadata for a running process returned by [`find_by_name`].
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    /// Verified process identifier (PID + creation timestamp).
    pub id: ProcessId,
    /// Parent process ID reported by ToolHelp.
    pub parent_pid: u32,
    /// Executable file name (without directory path).
    pub exe_name: String,
}

/// Result of [`find_by_name`]: the readable matching processes plus how many matching
/// entries could not be read, so callers can tell a complete enumeration from a partial one.
#[derive(Debug, Clone)]
pub struct ProcessDiscovery {
    /// Matching processes whose identity (PID + creation timestamp) was verified.
    pub processes: Vec<ProcessInfo>,
    /// Matching entries skipped because their identity could not be read — the process
    /// exited during enumeration or denied `PROCESS_QUERY_INFORMATION`. Non-matching
    /// entries are never opened and never counted. Zero means the enumeration is complete;
    /// `processes` empty with `skipped > 0` means the app may be running but unreadable,
    /// unlike both zero, which means it is not running.
    pub skipped: usize,
}

fn is_no_more_files(error: &windows::core::Error) -> bool {
    error.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0)
}

/// Accumulates enumerated `(exe_name, pid, parent_pid)` entries into a
/// [`ProcessDiscovery`], reading identity only for entries matching `exe_name`.
fn collect_discovery<I, F>(entries: I, exe_name: &str, mut identify: F) -> ProcessDiscovery
where
    I: IntoIterator<Item = (String, u32, u32)>,
    F: FnMut(u32) -> Result<ProcessId>,
{
    let mut processes = Vec::new();
    let mut skipped = 0;
    for (name, pid, parent_pid) in entries {
        if name.eq_ignore_ascii_case(exe_name) {
            match identify(pid) {
                Ok(id) => processes.push(ProcessInfo {
                    id,
                    parent_pid,
                    exe_name: name,
                }),
                Err(_) => skipped += 1,
            }
        }
    }
    ProcessDiscovery { processes, skipped }
}

/// Enumerates running processes whose executable file name matches `exe_name` (ASCII case-insensitive).
///
/// Matching processes that exit or deny `PROCESS_QUERY_INFORMATION` during enumeration are
/// counted in [`ProcessDiscovery::skipped`] instead of silently dropped.
///
/// # Errors
///
/// Returns [`Error::Win32`] if the process snapshot cannot be taken or enumeration fails.
/// An enumeration that ends because there are no more entries is not an error: it returns
/// whatever was found, possibly nothing.
pub fn find_by_name(exe_name: &str) -> Result<ProcessDiscovery> {
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(|source| {
        Error::Win32 {
            operation: "CreateToolhelp32Snapshot",
            source,
        }
    })?;
    let snapshot = SnapshotHandle(handle);

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if let Err(source) = unsafe { Process32FirstW(snapshot.0, &mut entry) } {
        if is_no_more_files(&source) {
            return Ok(ProcessDiscovery {
                processes: Vec::new(),
                skipped: 0,
            });
        }
        return Err(Error::Win32 {
            operation: "Process32FirstW",
            source,
        });
    }

    let mut entries = Vec::new();
    loop {
        entries.push((
            wide_to_string(&entry.szExeFile),
            entry.th32ProcessID,
            entry.th32ParentProcessID,
        ));
        match unsafe { Process32NextW(snapshot.0, &mut entry) } {
            Ok(()) => {}
            Err(source) if is_no_more_files(&source) => break,
            Err(source) => {
                return Err(Error::Win32 {
                    operation: "Process32NextW",
                    source,
                });
            }
        }
    }

    Ok(collect_discovery(entries, exe_name, ProcessId::from_pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_by_name_finds_current_exe_and_returns_empty_for_missing() {
        let exe = std::env::current_exe().expect("current_exe");
        let name = exe
            .file_name()
            .expect("exe file name")
            .to_string_lossy()
            .into_owned();
        let current_pid = std::process::id();

        let found = find_by_name(&name.to_ascii_uppercase()).expect("find_by_name");
        assert!(found.processes.iter().any(|p| p.id.pid == current_pid));
        assert_eq!(found.skipped, 0);

        let missing = find_by_name("__memleash_nonexistent__.exe").expect("find missing");
        assert!(missing.processes.is_empty());
        assert_eq!(missing.skipped, 0);
    }

    #[test]
    fn collect_discovery_counts_only_unreadable_matches() {
        let entries = vec![
            ("Spotify.exe".to_string(), 10, 1),
            ("spotify.EXE".to_string(), 11, 1),
            ("other.exe".to_string(), 12, 1),
        ];

        let discovery = collect_discovery(entries, "SPOTIFY.exe", |pid| match pid {
            10 => Ok(ProcessId {
                pid,
                creation_time: 42,
            }),
            11 => Err(Error::InvalidLimit(pid)),
            _ => panic!("identity read for non-matching pid {pid}"),
        });

        assert_eq!(discovery.processes.len(), 1);
        assert_eq!(discovery.processes[0].id.pid, 10);
        assert_eq!(discovery.processes[0].parent_pid, 1);
        assert_eq!(discovery.skipped, 1);
    }

    #[test]
    fn only_no_more_files_ends_enumeration_without_error() {
        let end = windows::core::Error::from_hresult(HRESULT::from_win32(ERROR_NO_MORE_FILES.0));
        assert!(is_no_more_files(&end));

        let denied = windows::core::Error::from_hresult(HRESULT::from_win32(5));
        assert!(!is_no_more_files(&denied));
    }
}
