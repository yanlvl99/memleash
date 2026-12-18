// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

use std::ffi::c_void;

use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    QUOTA_LIMITS_HARDWS_MAX_DISABLE, QUOTA_LIMITS_HARDWS_MAX_ENABLE,
    QUOTA_LIMITS_HARDWS_MIN_DISABLE, QUOTA_LIMITS_HARDWS_MIN_ENABLE,
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PEB, PROCESS_ACCESS_RIGHTS, PROCESS_BASIC_INFORMATION,
    PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA, PROCESS_VM_READ, RTL_USER_PROCESS_PARAMETERS,
};

use crate::error::{Error, Result};

const DEFAULT_MIN_PAGES: usize = 50;
const DEFAULT_MAX_PAGES: usize = 345;
const MIN_HARD_CAP_PAGES: usize = 20;
// Windows rejects hard working-set limits without a fluid gap between
// minimum and maximum (more than 8 pages); 16 is the proven margin.
const HARD_LIMIT_GAP_PAGES: usize = 16;

struct ProcessHandle(HANDLE);

/// Process ID paired with its kernel creation timestamp to guard against PID reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessId {
    /// Windows process ID.
    pub pid: u32,
    /// Creation timestamp from [`GetProcessTimes`](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes)
    /// as a [`FILETIME`](https://learn.microsoft.com/en-us/windows/win32/api/minwinbase/ns-minwinbase-filetime)
    /// (100-nanosecond intervals since 1601-01-01 UTC).
    pub creation_time: u64,
}

/// Point-in-time memory and CPU counters returned by [`inspect`].
#[derive(Debug, Clone, Copy)]
pub struct ProcessMetrics {
    /// Current working-set size in MiB.
    pub working_set_mb: f64,
    /// Cumulative page-fault count reported by `GetProcessMemoryInfo`.
    pub page_fault_count: u64,
    /// Cumulative kernel + user CPU time in milliseconds.
    pub cpu_time_ms: f64,
}

impl ProcessId {
    /// Opens `pid` with `PROCESS_QUERY_INFORMATION` and captures its creation timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OpenProcess`] if the process cannot be opened, or [`Error::Win32`] if `GetProcessTimes` fails.
    pub fn from_pid(pid: u32) -> Result<Self> {
        let handle = ProcessHandle::open(pid, PROCESS_QUERY_INFORMATION)?;
        let creation_time = handle.creation_time()?;
        Ok(Self { pid, creation_time })
    }
}

impl ProcessHandle {
    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<Self> {
        let handle = unsafe { OpenProcess(access, false, pid) }
            .map_err(|source| Error::OpenProcess { pid, source })?;
        Ok(Self(handle))
    }

    fn times(&self) -> Result<(u64, f64)> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();

        unsafe { GetProcessTimes(self.0, &mut creation, &mut exit, &mut kernel, &mut user) }
            .map_err(|source| Error::Win32 {
                operation: "GetProcessTimes",
                source,
            })?;

        let creation_time = crate::utils::filetime_to_u64(creation);
        let cpu_ticks = crate::utils::filetime_to_u64(kernel)
            .saturating_add(crate::utils::filetime_to_u64(user));
        let cpu_time_ms = cpu_ticks as f64 / 10_000.0;
        Ok((creation_time, cpu_time_ms))
    }

    fn creation_time(&self) -> Result<u64> {
        self.times().map(|(creation, _)| creation)
    }

    fn open_verified(target: ProcessId, access: PROCESS_ACCESS_RIGHTS) -> Result<Self> {
        let handle = Self::open(target.pid, access)?;
        let actual = handle.creation_time()?;
        if actual != target.creation_time {
            return Err(Error::PidReused {
                pid: target.pid,
                expected: target.creation_time,
                actual,
            });
        }
        Ok(handle)
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn page_size() -> usize {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut info) };
    (info.dwPageSize as usize).max(4096)
}

/// Trims as many pages as possible from `target`'s working set via
/// [`EmptyWorkingSet`](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-emptyworkingset).
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::PidReused`], or [`Error::Win32`].
pub fn empty_working_set(target: ProcessId) -> Result<()> {
    let handle =
        ProcessHandle::open_verified(target, PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA)?;
    unsafe { EmptyWorkingSet(handle.0) }.map_err(|source| Error::Win32 {
        operation: "EmptyWorkingSet",
        source,
    })?;
    Ok(())
}

/// Applies a hard maximum working-set limit of `max_mb` MiB (`QUOTA_LIMITS_HARDWS_MAX_ENABLE`)
/// via [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex).
///
/// # Errors
///
/// Returns [`Error::InvalidLimit`] if `max_mb == 0`, or [`Error::OpenProcess`],
/// [`Error::PidReused`], or [`Error::Win32`] on OS failure.
pub fn cap(target: ProcessId, max_mb: u32) -> Result<()> {
    if max_mb == 0 {
        return Err(Error::InvalidLimit(max_mb));
    }
    let max_bytes = crate::utils::mb_to_bytes(max_mb as usize);
    let min_bytes = (MIN_HARD_CAP_PAGES * page_size()).min(max_bytes);
    set_working_set(
        target,
        min_bytes,
        max_bytes,
        QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE,
    )
}

/// Applies hard minimum and maximum working-set limits of `min_mb` and `max_mb` MiB
/// (`QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE`) via
/// [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex).
///
/// Unlike [`cap`], which only bounds the ceiling, the working set will not fall
/// below `min_mb` nor exceed `max_mb`; pass `min_mb == max_mb` to pin it to a
/// specific size — the effective ceiling is then `min_mb` plus 16 pages,
/// because Windows requires a fluid gap between hard limits and rejects
/// equal bounds. Applying the limits does not fault pages in: a working set
/// currently below `min_mb` stays below it until the process touches pages
/// again. The values are the caller's policy: they are working-set limits, not
/// the allowed cap range described by `RoleConfig::min_mb`/`max_mb` in
/// `memleash-profiles`. Windows allocates minimum working sets first-come,
/// first-served, so a request can be denied when other processes already hold
/// the allowance — applying the same floor to every process in a role
/// multiplies that reservation. Denial is returned as [`Error::Win32`], never
/// clamped silently. Use [`release`] to return to the Windows default soft
/// limits.
///
/// # Errors
///
/// Returns [`Error::InvalidLimit`] if `min_mb == 0`, if `max_mb < min_mb`, or if a
/// value overflows the byte conversion, or [`Error::OpenProcess`],
/// [`Error::PidReused`], or [`Error::Win32`] on OS failure.
pub fn set_working_set_limits(target: ProcessId, min_mb: u32, max_mb: u32) -> Result<()> {
    if min_mb == 0 {
        return Err(Error::InvalidLimit(min_mb));
    }
    if max_mb < min_mb {
        return Err(Error::InvalidLimit(max_mb));
    }
    let min_bytes = (min_mb as usize)
        .checked_mul(1024 * 1024)
        .ok_or(Error::InvalidLimit(min_mb))?;
    let mut max_bytes = (max_mb as usize)
        .checked_mul(1024 * 1024)
        .ok_or(Error::InvalidLimit(max_mb))?;
    if min_mb == max_mb {
        max_bytes = max_bytes
            .checked_add(HARD_LIMIT_GAP_PAGES * page_size())
            .ok_or(Error::InvalidLimit(max_mb))?;
    }
    set_working_set(
        target,
        min_bytes,
        max_bytes,
        QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE,
    )
}

fn set_working_set(
    target: ProcessId,
    min_bytes: usize,
    max_bytes: usize,
    flags: SETPROCESSWORKINGSETSIZEEX_FLAGS,
) -> Result<()> {
    let handle =
        ProcessHandle::open_verified(target, PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA)?;
    unsafe { SetProcessWorkingSetSizeEx(handle.0, min_bytes, max_bytes, flags) }.map_err(
        |source| Error::Win32 {
            operation: "SetProcessWorkingSetSizeEx",
            source,
        },
    )?;
    Ok(())
}

/// Restores `target` to Windows default soft working-set limits (50 / 345 pages, hard max disabled)
/// per [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex).
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::PidReused`], or [`Error::Win32`].
pub fn release(target: ProcessId) -> Result<()> {
    let page = page_size();
    set_working_set(
        target,
        DEFAULT_MIN_PAGES * page,
        DEFAULT_MAX_PAGES * page,
        QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE,
    )
}

/// Reads working-set size, page faults, and cumulative CPU time in a single handle open.
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::PidReused`], or [`Error::Win32`].
pub fn inspect(target: ProcessId) -> Result<ProcessMetrics> {
    let handle = ProcessHandle::open_verified(target, PROCESS_QUERY_INFORMATION)?;
    let (_, cpu_time_ms) = handle.times()?;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    unsafe { GetProcessMemoryInfo(handle.0, &mut counters, counters.cb) }.map_err(|source| {
        Error::Win32 {
            operation: "GetProcessMemoryInfo",
            source,
        }
    })?;
    Ok(ProcessMetrics {
        working_set_mb: counters.WorkingSetSize as f64 / (1024.0 * 1024.0),
        page_fault_count: counters.PageFaultCount as u64,
        cpu_time_ms,
    })
}

/// Returns `target`'s current working-set size in MiB. Shorthand for [`inspect`].
///
/// # Errors
///
/// Same as [`inspect`].
pub fn working_set_mb(target: ProcessId) -> Result<f64> {
    inspect(target).map(|m| m.working_set_mb)
}

fn read_remote_struct<T: Default>(handle: HANDLE, address: *const c_void) -> Result<T> {
    let mut value = T::default();
    unsafe {
        ReadProcessMemory(
            handle,
            address,
            (&raw mut value).cast::<c_void>(),
            std::mem::size_of::<T>(),
            None,
        )
    }
    .map_err(|source| Error::Win32 {
        operation: "ReadProcessMemory",
        source,
    })?;
    Ok(value)
}

/// Reads `target`'s command line from its remote PEB via `NtQueryInformationProcess` and `ReadProcessMemory`.
///
/// # Errors
///
/// Returns [`Error::OpenProcess`] (requires `PROCESS_QUERY_INFORMATION | PROCESS_VM_READ`),
/// [`Error::PidReused`], or [`Error::Win32`].
pub fn command_line(target: ProcessId) -> Result<String> {
    let handle = ProcessHandle::open_verified(target, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;

    let mut pbi = PROCESS_BASIC_INFORMATION::default();
    let mut return_len = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            handle.0,
            ProcessBasicInformation,
            (&raw mut pbi).cast::<c_void>(),
            std::mem::size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            &raw mut return_len,
        )
    };
    status.ok().map_err(|source| Error::Win32 {
        operation: "NtQueryInformationProcess",
        source,
    })?;

    if pbi.PebBaseAddress.is_null() {
        return Ok(String::new());
    }

    let peb: PEB = read_remote_struct(handle.0, pbi.PebBaseAddress.cast::<c_void>())?;
    if peb.ProcessParameters.is_null() {
        return Ok(String::new());
    }

    let params: RTL_USER_PROCESS_PARAMETERS =
        read_remote_struct(handle.0, peb.ProcessParameters.cast::<c_void>())?;

    let byte_len = params.CommandLine.Length as usize;
    if byte_len == 0 || params.CommandLine.Buffer.is_null() {
        return Ok(String::new());
    }

    let char_len = byte_len / 2;
    let mut buffer = vec![0u16; char_len];
    unsafe {
        ReadProcessMemory(
            handle.0,
            params.CommandLine.Buffer.0.cast::<c_void>(),
            buffer.as_mut_ptr().cast::<c_void>(),
            char_len * 2,
            None,
        )
    }
    .map_err(|source| Error::Win32 {
        operation: "ReadProcessMemory",
        source,
    })?;

    Ok(String::from_utf16_lossy(&buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_limit_and_reused_pid() {
        let me = ProcessId::from_pid(std::process::id()).expect("open current process");
        assert!(matches!(cap(me, 0), Err(Error::InvalidLimit(0))));
        assert!(matches!(
            set_working_set_limits(me, 0, 24),
            Err(Error::InvalidLimit(0))
        ));
        assert!(matches!(
            set_working_set_limits(me, 24, 12),
            Err(Error::InvalidLimit(12))
        ));
        // Only reachable where usize is 32-bit: on 64-bit targets every
        // u32 MiB value fits the byte conversion.
        #[cfg(target_pointer_width = "32")]
        assert!(matches!(
            set_working_set_limits(me, u32::MAX, u32::MAX),
            Err(Error::InvalidLimit(u32::MAX))
        ));

        let stale = ProcessId {
            pid: me.pid,
            creation_time: 0,
        };
        assert!(matches!(release(stale), Err(Error::PidReused { .. })));
    }

    #[test]
    fn inspect_and_command_line_read_current_process() {
        let me = ProcessId::from_pid(std::process::id()).expect("open current process");
        let metrics = inspect(me).expect("inspect current process");
        assert!(metrics.working_set_mb > 0.0);

        let cmd = command_line(me).expect("read current command line");
        assert!(!cmd.is_empty());
    }

    #[test]
    fn cap_trim_limits_and_release_cycle() {
        let me = ProcessId::from_pid(std::process::id()).expect("open current process");
        let page = page_size();
        let mut buf = vec![1u8; crate::utils::mb_to_bytes(48)];

        let touch_all = |data: &mut [u8], val: u8| {
            for b in data.iter_mut().step_by(page) {
                *b = val;
            }
            std::hint::black_box(data);
        };

        touch_all(&mut buf, 1);
        let before = working_set_mb(me).expect("ws before");

        cap(me, 16).expect("cap");
        empty_working_set(me).expect("empty_working_set");
        let after_trim = working_set_mb(me).expect("ws after trim");

        touch_all(&mut buf, 2);
        let while_capped = working_set_mb(me).expect("ws while capped");

        // Grow back well above the 24 MB floor before judging the trim:
        // raising a hard minimum does not fault pages back in, so trimming
        // from the capped size would prove nothing about the floor.
        release(me).expect("release before limits");
        touch_all(&mut buf, 3);
        let regrown = working_set_mb(me).expect("ws regrown before limits");

        set_working_set_limits(me, 24, 24).expect("set_working_set_limits");
        empty_working_set(me).expect("empty_working_set after limits");
        let at_floor = working_set_mb(me).expect("ws after trim with limits");

        touch_all(&mut buf, 4);
        let while_pinned = working_set_mb(me).expect("ws while pinned");

        release(me).expect("release");
        touch_all(&mut buf, 5);
        let after_release = working_set_mb(me).expect("ws after release");

        drop(buf);

        assert!(
            before >= 40.0,
            "expected >= 40 MB allocated, got {before:.2} MB"
        );
        assert!(
            after_trim < before,
            "expected trim to drop WS: before={before:.2} MB, after_trim={after_trim:.2} MB"
        );
        assert!(
            while_capped <= 22.0,
            "expected 16 MB cap to hold while touching 48 MB, got {while_capped:.2} MB"
        );
        assert!(
            regrown >= 35.0,
            "expected release to regrow WS well above the 24 MB floor before \
             trimming, got {regrown:.2} MB"
        );
        assert!(
            (18.0..=30.0).contains(&at_floor) && at_floor >= after_trim + 8.0,
            "expected trim from {regrown:.2} MB to land near the 24 MB floor \
             (control trim without floor: {after_trim:.2} MB), got {at_floor:.2} MB"
        );
        assert!(
            while_pinned <= 30.0,
            "expected 24 MB hard limits to hold while touching 48 MB, got {while_pinned:.2} MB"
        );
        assert!(
            after_release >= 35.0 && after_release > while_pinned + 10.0,
            "expected release to allow expansion: capped={while_capped:.2} MB, released={after_release:.2} MB"
        );
    }

    // Temporary diagnostic probe, not a gate: probe 1 showed min == max
    // with a hard floor returns ERROR_INVALID_PARAMETER while 24/32 MiB
    // with both hard is accepted. This logs the smallest gap above the
    // floor Windows accepts, and whether min == max is also rejected
    // with a soft floor, via the panic message. Remove once known.
    #[test]
    fn probe_working_set_limit_combinations() {
        let me = ProcessId::from_pid(std::process::id()).expect("open current process");
        let mib = 1024 * 1024;
        let page = page_size();
        let hard = QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE;
        let mut cases = Vec::new();
        for gap_pages in [1, 16, 64, 256, 1024] {
            cases.push((
                format!("24MiB/+{gap_pages}p MIN_ENABLE|MAX_ENABLE"),
                24 * mib,
                24 * mib + gap_pages * page,
                hard,
            ));
        }
        for gap_mib in [1, 2, 4] {
            cases.push((
                format!("24MiB/+{gap_mib}MiB MIN_ENABLE|MAX_ENABLE"),
                24 * mib,
                (24 + gap_mib) * mib,
                hard,
            ));
        }
        cases.extend([
            (
                "24/24 MIN_DISABLE|MAX_ENABLE".to_string(),
                24 * mib,
                24 * mib,
                QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE,
            ),
            (
                "24/24 MIN_DISABLE|MAX_DISABLE".to_string(),
                24 * mib,
                24 * mib,
                QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE,
            ),
            ("1/1 MIN_ENABLE|MAX_ENABLE".to_string(), mib, mib, hard),
            ("1/2 MIN_ENABLE|MAX_ENABLE".to_string(), mib, 2 * mib, hard),
        ]);
        let mut report = String::from("working-set limit probe results:");
        for (label, min_bytes, max_bytes, flags) in cases {
            let outcome = match set_working_set(me, min_bytes, max_bytes, flags) {
                Ok(()) => "Ok".to_string(),
                Err(e) => format!("Err({e:?})"),
            };
            report.push_str(&format!("\n  {label}: {outcome}"));
            let _ = release(me);
        }
        let _ = release(me);
        panic!("{report}");
    }
}
