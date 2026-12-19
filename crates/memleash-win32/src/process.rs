// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Duration;

use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    QUOTA_LIMITS_HARDWS_MAX_DISABLE, QUOTA_LIMITS_HARDWS_MAX_ENABLE,
    QUOTA_LIMITS_HARDWS_MIN_DISABLE, QUOTA_LIMITS_HARDWS_MIN_ENABLE,
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PEB, PROCESS_ACCESS_RIGHTS, PROCESS_BASIC_INFORMATION,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_TERMINATE, PROCESS_VM_READ, QueryFullProcessImageNameW,
    RTL_USER_PROCESS_PARAMETERS, TerminateProcess, WaitForSingleObject,
};
use windows::core::PWSTR;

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
    /// Current private working-set size in MiB, or `None` when Windows does
    /// not report it (see [`inspect`]).
    pub private_working_set_mb: Option<f64>,
    /// Private commit charge in MiB, or `None` when Windows does not report
    /// it (see [`inspect`]).
    pub private_mb: Option<f64>,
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
    /// Returns [`Error::ProcessGone`] if the PID does not exist, [`Error::OpenProcess`] if it cannot be opened, or [`Error::Win32`] if `GetProcessTimes` fails.
    pub fn from_pid(pid: u32) -> Result<Self> {
        let handle = ProcessHandle::open(pid, PROCESS_QUERY_INFORMATION)?;
        let creation_time = handle.creation_time()?;
        Ok(Self { pid, creation_time })
    }
}

impl ProcessHandle {
    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<Self> {
        let handle = unsafe { OpenProcess(access, false, pid) }
            .map_err(|source| Error::from_open_process(pid, source))?;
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
        let actual = handle.creation_time().map_err(|error| match error {
            Error::Win32 { operation, source } => {
                Error::from_verified_operation(target.pid, operation, source)
            }
            other => other,
        })?;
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
/// Returns [`Error::OpenProcess`], [`Error::ProcessGone`],
/// [`Error::PidReused`], or [`Error::Win32`].
pub fn empty_working_set(target: ProcessId) -> Result<()> {
    let handle =
        ProcessHandle::open_verified(target, PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA)?;
    unsafe { EmptyWorkingSet(handle.0) }
        .map_err(|source| Error::from_verified_operation(target.pid, "EmptyWorkingSet", source))?;
    Ok(())
}

/// Applies a hard maximum working-set limit of `max_mb` MiB (`QUOTA_LIMITS_HARDWS_MAX_ENABLE`)
/// via [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex).
///
/// # Errors
///
/// Returns [`Error::InvalidLimit`] if `max_mb == 0`, or [`Error::OpenProcess`],
/// [`Error::ProcessGone`] if the process exited before the call,
/// [`Error::PidReused`], or [`Error::Win32`] on OS failure. A limit Windows
/// itself rejects (for example, larger than the machine can grant) is
/// [`Error::Win32`], never [`Error::ProcessGone`]: the set call reports
/// both as `ERROR_INVALID_PARAMETER`, so only a process already gone
/// before the call is named gone.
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
        false,
    )
}

/// Applies hard minimum and maximum working-set limits of `min_mb` and `max_mb` MiB
/// (`QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE`) via
/// [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex).
///
/// Unlike [`cap`], which only bounds the ceiling, the hard minimum protects
/// the working set against the memory manager trimming it under pressure,
/// and the hard maximum bounds its growth; pass `min_mb == max_mb` to pin it
/// to a specific size — the effective ceiling is then `min_mb` plus 16 pages,
/// because Windows requires a fluid gap between hard limits and rejects
/// equal bounds. An explicit [`empty_working_set`] still empties the working
/// set regardless of the floor, so to release memory and then bound it,
/// trim first and apply these limits after; no resident minimum is promised
/// right after a trim. Applying the limits does not fault pages in: a
/// working set currently below `min_mb` stays below it until the process
/// touches pages again. The values are the caller's policy: they are working-set limits, not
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
/// [`Error::ProcessGone`] if the process exited before the call,
/// [`Error::PidReused`], or [`Error::Win32`] on OS failure. As in [`cap`],
/// a limit Windows itself rejects is [`Error::Win32`], never
/// [`Error::ProcessGone`].
pub fn set_working_set_limits(target: ProcessId, min_mb: u32, max_mb: u32) -> Result<()> {
    let (min_bytes, max_bytes) = hard_limit_bytes(min_mb, max_mb)?;
    set_working_set(
        target,
        min_bytes,
        max_bytes,
        QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE,
        false,
    )
}

/// Validates hard limits and converts them to bytes, adding the fluid
/// gap to the ceiling when `min_mb == max_mb`. Shared by
/// [`set_working_set_limits`] and the pre-trim check in `pin_sequence`,
/// so both reject exactly the same values.
fn hard_limit_bytes(min_mb: u32, max_mb: u32) -> Result<(usize, usize)> {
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
    Ok((min_bytes, max_bytes))
}

/// What the optional trim step of [`pin_working_set`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinTrim {
    /// No trim was requested, so none ran.
    NotRequested,
    /// The working set was emptied before the limit was applied.
    Trimmed,
    /// The trim was requested but failed; the limit was still applied.
    TrimFailed,
}

/// Outcome of [`pin_working_set`].
#[derive(Debug)]
pub struct PinOutcome {
    /// What the optional trim step did.
    pub trim: PinTrim,
    /// Why pinning was refused, when the fallback had to be used; `None`
    /// when the hard floor and ceiling were pinned at the chosen value.
    pub pin_error: Option<Error>,
}

/// Pins `target`'s working set to `limit_mb` MiB: optional trim first, then
/// hard floor and ceiling at the same value via [`set_working_set_limits`],
/// then a ceiling-only [`cap`] fallback if pinning is refused.
///
/// The order is load-bearing. [`empty_working_set`] ignores a hard floor, so
/// trimming after pinning would empty the process anyway; trimming first
/// releases the pages and the pinned limits then bound how far the working
/// set grows back. Windows can also refuse the hard-floor reservation
/// itself, in which case the fallback keeps the process limited by the
/// ceiling alone instead of leaving it unlimited. The fallback only runs
/// when pinning fails with [`Error::Win32`]; an error that would fail the
/// fallback identically ([`Error::PidReused`], [`Error::InvalidLimit`],
/// [`Error::OpenProcess`]) surfaces directly instead of being masked by a
/// second failure; [`Error::ProcessGone`] surfaces directly too, since a
/// process that exited cannot be capped either. A fallback failure is
/// returned as the error; a trim failure is not, and is reported in
/// [`PinOutcome::trim`]. Use [`release`]
/// to return to the Windows default soft limits.
///
/// # Errors
///
/// Returns [`Error::InvalidLimit`] if `limit_mb == 0`, or [`Error::OpenProcess`],
/// [`Error::ProcessGone`] if the process exited before pinning,
/// [`Error::PidReused`], or [`Error::Win32`] when pinning and any fallback fail.
pub fn pin_working_set(target: ProcessId, limit_mb: u32, trim_first: bool) -> Result<PinOutcome> {
    pin_sequence(
        limit_mb,
        trim_first,
        || empty_working_set(target),
        || set_working_set_limits(target, limit_mb, limit_mb),
        || cap(target, limit_mb),
    )
}

fn pin_sequence(
    limit_mb: u32,
    trim_first: bool,
    trim: impl FnOnce() -> Result<()>,
    pin: impl FnOnce() -> Result<()>,
    ceiling_fallback: impl FnOnce() -> Result<()>,
) -> Result<PinOutcome> {
    // Validate before any mutation: an invalid limit must not trim first
    // and only then fail. Same helper the pin step itself runs.
    hard_limit_bytes(limit_mb, limit_mb)?;
    let trim = if !trim_first {
        PinTrim::NotRequested
    } else if trim().is_ok() {
        PinTrim::Trimmed
    } else {
        PinTrim::TrimFailed
    };
    match pin() {
        Ok(()) => Ok(PinOutcome {
            trim,
            pin_error: None,
        }),
        Err(pin_error) if !matches!(pin_error, Error::Win32 { .. }) => Err(pin_error),
        Err(pin_error) => {
            ceiling_fallback()?;
            Ok(PinOutcome {
                trim,
                pin_error: Some(pin_error),
            })
        }
    }
}

/// `map_gone` is only for calls whose limits are fixed and known-valid
/// ([`release`]): there `ERROR_INVALID_PARAMETER` can only mean the
/// process exited. With caller-supplied limits the same code also means
/// Windows rejected the limit itself, so it stays [`Error::Win32`] rather
/// than claiming a live process is gone.
fn set_working_set(
    target: ProcessId,
    min_bytes: usize,
    max_bytes: usize,
    flags: SETPROCESSWORKINGSETSIZEEX_FLAGS,
    map_gone: bool,
) -> Result<()> {
    let handle =
        ProcessHandle::open_verified(target, PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA)?;
    unsafe { SetProcessWorkingSetSizeEx(handle.0, min_bytes, max_bytes, flags) }
        .map_err(|source| set_working_set_error(target.pid, source, map_gone))?;
    Ok(())
}

fn set_working_set_error(pid: u32, source: windows::core::Error, map_gone: bool) -> Error {
    if map_gone {
        Error::from_verified_operation(pid, "SetProcessWorkingSetSizeEx", source)
    } else {
        Error::Win32 {
            operation: "SetProcessWorkingSetSizeEx",
            source,
        }
    }
}

/// Restores `target` to Windows default soft working-set limits (50 / 345 pages, hard max disabled)
/// per [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex).
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::ProcessGone`],
/// [`Error::PidReused`], or [`Error::Win32`].
pub fn release(target: ProcessId) -> Result<()> {
    let page = page_size();
    set_working_set(
        target,
        DEFAULT_MIN_PAGES * page,
        DEFAULT_MAX_PAGES * page,
        QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE,
        true,
    )
}

/// Reads working-set size, private working set, private commit, page
/// faults, and cumulative CPU time in a single handle open.
///
/// The private counters come from
/// [`PROCESS_MEMORY_COUNTERS_EX2`](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex2),
/// which Windows only reports since the September 2023 cumulative update
/// for Windows 10/11 22H2. When that read fails or reports zero,
/// [`ProcessMetrics::private_working_set_mb`] and
/// [`ProcessMetrics::private_mb`] are `None` and the remaining counters
/// still come from the base `PROCESS_MEMORY_COUNTERS` read.
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::ProcessGone`],
/// [`Error::PidReused`], or [`Error::Win32`] if the base memory counters
/// cannot be read.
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

    let mut extended = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let extended_ok = unsafe {
        GetProcessMemoryInfo(
            handle.0,
            (&raw mut extended).cast::<PROCESS_MEMORY_COUNTERS>(),
            extended.cb,
        )
    }
    .is_ok();
    let to_mb = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    let working_set_mb = if extended_ok {
        to_mb(extended.WorkingSetSize)
    } else {
        to_mb(counters.WorkingSetSize)
    };
    let private_working_set_mb = (extended_ok && extended.PrivateWorkingSetSize > 0)
        .then(|| to_mb(extended.PrivateWorkingSetSize));
    let private_mb =
        (extended_ok && extended.PrivateUsage > 0).then(|| to_mb(extended.PrivateUsage));

    Ok(ProcessMetrics {
        working_set_mb,
        private_working_set_mb,
        private_mb,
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

/// Returns the full image path of the verified process `target` via
/// [`QueryFullProcessImageNameW`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-queryfullprocessimagenamew).
///
/// Identity is revalidated on the same handle the path is read from, so a
/// recycled PID yields [`Error::PidReused`] instead of another process's
/// path. Opens with `PROCESS_QUERY_LIMITED_INFORMATION` only.
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::ProcessGone`],
/// [`Error::PidReused`], or [`Error::Win32`].
pub fn image_path(target: ProcessId) -> Result<PathBuf> {
    let handle = ProcessHandle::open_verified(target, PROCESS_QUERY_LIMITED_INFORMATION)?;
    // Long paths can reach 32k UTF-16 code units.
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .map_err(|source| Error::Win32 {
        operation: "QueryFullProcessImageNameW",
        source,
    })?;
    Ok(PathBuf::from(String::from_utf16_lossy(
        &buffer[..length as usize],
    )))
}

/// Terminates the verified process `target` with `exit_code` via
/// [`TerminateProcess`](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-terminateprocess),
/// then waits up to `wait` for it to exit on the same handle.
///
/// Identity is revalidated on the handle that is terminated, so a recycled
/// PID yields [`Error::PidReused`] and the new process is never touched.
/// Returns `true` when the process exited within `wait`, `false` when it
/// was still running after it.
///
/// # Errors
///
/// Returns [`Error::OpenProcess`], [`Error::ProcessGone`],
/// [`Error::PidReused`], or [`Error::Win32`].
pub fn terminate(target: ProcessId, exit_code: u32, wait: Duration) -> Result<bool> {
    // `SYNCHRONIZE` (0x0010_0000) is what lets the wait below observe
    // the exit; without it `WaitForSingleObject` fails outright.
    let access = PROCESS_ACCESS_RIGHTS(
        PROCESS_TERMINATE.0 | PROCESS_QUERY_LIMITED_INFORMATION.0 | 0x0010_0000,
    );
    let handle = ProcessHandle::open_verified(target, access)?;
    unsafe { TerminateProcess(handle.0, exit_code) }
        .map_err(|source| Error::from_verified_operation(target.pid, "TerminateProcess", source))?;
    let outcome = unsafe { WaitForSingleObject(handle.0, wait_ms(wait)) };
    match classify_wait(outcome) {
        Some(exited) => Ok(exited),
        // `WAIT_FAILED`: report the system error, not the outcome value.
        None => Err(Error::Win32 {
            operation: "WaitForSingleObject",
            source: windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(
                unsafe { GetLastError() }.0,
            )),
        }),
    }
}

/// `u32::MAX` is `INFINITE` to `WaitForSingleObject`; cap below it so a
/// huge `wait` — including exactly `u32::MAX` milliseconds — still times
/// out instead of blocking forever.
fn wait_ms(wait: Duration) -> u32 {
    u32::try_from(wait.as_millis())
        .unwrap_or(u32::MAX)
        .min(u32::MAX - 1)
}

/// `Some(true)` when the process exited, `Some(false)` on timeout, `None`
/// when the wait itself failed.
fn classify_wait(outcome: windows::Win32::Foundation::WAIT_EVENT) -> Option<bool> {
    if outcome == WAIT_OBJECT_0 {
        Some(true)
    } else if outcome == WAIT_TIMEOUT {
        Some(false)
    } else {
        None
    }
}

/// Reads `target`'s command line from its remote PEB via `NtQueryInformationProcess` and `ReadProcessMemory`.
///
/// # Errors
///
/// Returns [`Error::OpenProcess`] (requires `PROCESS_QUERY_INFORMATION | PROCESS_VM_READ`),
/// [`Error::ProcessGone`], [`Error::PidReused`], or [`Error::Win32`].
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

    /// Tests that mutate this process's own working set must not run
    /// concurrently: an accepted huge cap would replace the cycle test's
    /// 16 MB cap mid-touch.
    static OWN_WORKING_SET: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn own_working_set() -> std::sync::MutexGuard<'static, ()> {
        OWN_WORKING_SET
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn rejects_zero_limit_and_reused_pid() {
        let _guard = own_working_set();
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

        assert!(matches!(
            pin_working_set(me, 0, false),
            Err(Error::InvalidLimit(0))
        ));
        assert!(matches!(
            pin_working_set(me, 0, true),
            Err(Error::InvalidLimit(0))
        ));

        // A huge caller limit never reports the live process gone. The
        // hard-minimum set is rejected by Windows and stays Win32; a huge
        // ceiling-only cap may simply be accepted, and pin then reports
        // the rejected pin in its outcome instead of skipping fallback.
        assert!(
            matches!(
                set_working_set_limits(me, u32::MAX, u32::MAX),
                Err(Error::Win32 { .. })
            ),
            "huge hard limits must stay Win32"
        );
        assert!(
            matches!(cap(me, u32::MAX), Ok(()) | Err(Error::Win32 { .. })),
            "huge cap must be accepted or Win32, never ProcessGone"
        );
        match pin_working_set(me, u32::MAX, false) {
            Ok(outcome) => assert!(
                matches!(outcome.pin_error, Some(Error::Win32 { .. })),
                "rejected pin must report Win32: {outcome:?}"
            ),
            Err(error) => assert!(
                matches!(error, Error::Win32 { .. }),
                "huge pin must fail as Win32, never ProcessGone: {error:?}"
            ),
        }
        let _ = release(me);

        let stale = ProcessId {
            pid: me.pid,
            creation_time: 0,
        };
        assert!(matches!(release(stale), Err(Error::PidReused { .. })));
        assert!(matches!(
            pin_working_set(stale, 24, false),
            Err(Error::PidReused { .. })
        ));
    }

    #[test]
    fn set_working_set_error_maps_gone_only_for_fixed_limits() {
        let invalid = || windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(87));
        // Caller-supplied limits: 87 may be the limit itself, stays Win32.
        assert!(matches!(
            set_working_set_error(7, invalid(), false),
            Error::Win32 { .. }
        ));
        // Fixed limits (release): 87 can only mean the process exited.
        assert!(matches!(
            set_working_set_error(7, invalid(), true),
            Error::ProcessGone { pid: 7 }
        ));
        let denied = windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(5));
        assert!(set_working_set_error(7, denied, true).is_access_denied());
    }

    fn win32_error() -> Error {
        Error::Win32 {
            operation: "SetProcessWorkingSetSizeEx",
            source: windows::core::Error::from_hresult(windows::core::HRESULT(
                0x8007_0005_u32 as i32,
            )),
        }
    }

    #[test]
    fn pin_sequence_trims_before_pinning() {
        // The order is the point: emptying after pinning would ignore the
        // hard floor, so the recorded call order must be trim, then pin,
        // with no fallback when the pin holds.
        let calls = std::cell::RefCell::new(Vec::new());
        let outcome = pin_sequence(
            24,
            true,
            || {
                calls.borrow_mut().push("trim");
                Ok(())
            },
            || {
                calls.borrow_mut().push("pin");
                Ok(())
            },
            || {
                calls.borrow_mut().push("fallback");
                Ok(())
            },
        )
        .expect("sequence succeeds");
        assert_eq!(*calls.borrow(), ["trim", "pin"]);
        assert_eq!(outcome.trim, PinTrim::Trimmed);
        assert!(outcome.pin_error.is_none());

        let calls = std::cell::RefCell::new(Vec::new());
        let outcome = pin_sequence(
            24,
            false,
            || {
                calls.borrow_mut().push("trim");
                Ok(())
            },
            || {
                calls.borrow_mut().push("pin");
                Ok(())
            },
            || {
                calls.borrow_mut().push("fallback");
                Ok(())
            },
        )
        .expect("sequence succeeds without trim");
        assert_eq!(*calls.borrow(), ["pin"]);
        assert_eq!(outcome.trim, PinTrim::NotRequested);
        assert!(outcome.pin_error.is_none());
    }

    #[test]
    fn pin_sequence_rejects_invalid_limit_before_trimming() {
        // An invalid limit must fail before any mutation: with trim
        // requested, neither trim, pin, nor fallback may run.
        let calls = std::cell::RefCell::new(Vec::new());
        let error = pin_sequence(
            0,
            true,
            || {
                calls.borrow_mut().push("trim");
                Ok(())
            },
            || {
                calls.borrow_mut().push("pin");
                Ok(())
            },
            || {
                calls.borrow_mut().push("fallback");
                Ok(())
            },
        )
        .expect_err("zero limit is invalid");
        assert!(matches!(error, Error::InvalidLimit(0)));
        assert!(calls.borrow().is_empty());

        // Only reachable where usize is 32-bit: on 64-bit targets every
        // u32 MiB value fits the byte conversion.
        #[cfg(target_pointer_width = "32")]
        {
            let calls = std::cell::RefCell::new(Vec::new());
            let error = pin_sequence(
                u32::MAX,
                true,
                || {
                    calls.borrow_mut().push("trim");
                    Ok(())
                },
                || Ok(()),
                || Ok(()),
            )
            .expect_err("overflowing limit is invalid");
            assert!(matches!(error, Error::InvalidLimit(u32::MAX)));
            assert!(calls.borrow().is_empty());
        }
    }

    #[test]
    fn pin_sequence_falls_back_to_ceiling_only_on_win32_pin_error() {
        let calls = std::cell::RefCell::new(Vec::new());
        let outcome = pin_sequence(
            24,
            true,
            || {
                calls.borrow_mut().push("trim");
                Ok(())
            },
            || {
                calls.borrow_mut().push("pin");
                Err(win32_error())
            },
            || {
                calls.borrow_mut().push("fallback");
                Ok(())
            },
        )
        .expect("fallback keeps the process limited");
        assert_eq!(*calls.borrow(), ["trim", "pin", "fallback"]);
        assert!(matches!(outcome.pin_error, Some(Error::Win32 { .. })));

        // Errors the fallback would hit identically surface as themselves;
        // the fallback never runs.
        for pin_error in [
            Error::PidReused {
                pid: 1,
                expected: 1,
                actual: 2,
            },
            Error::InvalidLimit(0),
            Error::OpenProcess {
                pid: 1,
                source: windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x8007_0005_u32 as i32,
                )),
            },
            // A process that exited cannot be capped either: no fallback.
            Error::ProcessGone { pid: 1 },
        ] {
            let calls = std::cell::RefCell::new(Vec::new());
            let error = pin_sequence(
                24,
                false,
                || Ok(()),
                || Err(pin_error),
                || {
                    calls.borrow_mut().push("fallback");
                    Ok(())
                },
            )
            .expect_err("pin error surfaces directly");
            assert!(matches!(
                error,
                Error::PidReused { .. }
                    | Error::InvalidLimit(0)
                    | Error::OpenProcess { .. }
                    | Error::ProcessGone { .. }
            ));
            assert!(calls.borrow().is_empty());
        }
    }

    #[test]
    fn pin_sequence_tolerates_trim_failure_and_surfaces_fallback_failure() {
        let outcome = pin_sequence(24, true, || Err(win32_error()), || Ok(()), || Ok(()))
            .expect("trim failure is best-effort");
        assert_eq!(outcome.trim, PinTrim::TrimFailed);
        assert!(outcome.pin_error.is_none());

        let error = pin_sequence(
            24,
            false,
            || Ok(()),
            || Err(win32_error()),
            || Err(Error::InvalidLimit(0)),
        )
        .expect_err("fallback failure surfaces");
        assert!(matches!(error, Error::InvalidLimit(0)));
    }

    #[test]
    fn image_path_reads_verified_process() {
        let me = ProcessId::from_pid(std::process::id()).expect("current ProcessId");
        let path = image_path(me).expect("image path of current process");
        let exe = std::env::current_exe().expect("current exe");
        assert_eq!(
            path.to_string_lossy().to_lowercase(),
            exe.to_string_lossy().to_lowercase()
        );

        let stale = ProcessId {
            pid: me.pid,
            creation_time: me.creation_time.wrapping_add(1),
        };
        assert!(matches!(image_path(stale), Err(Error::PidReused { .. })));
    }

    #[test]
    fn terminate_only_touches_verified_identity() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("spawn ping");
        let target = ProcessId::from_pid(child.id()).expect("child ProcessId");

        // A stale identity must not terminate the process now at that PID.
        let stale = ProcessId {
            pid: target.pid,
            creation_time: target.creation_time.wrapping_add(1),
        };
        assert!(matches!(
            terminate(stale, 1, Duration::from_secs(3)),
            Err(Error::PidReused { .. })
        ));
        assert!(
            child.try_wait().expect("child status").is_none(),
            "stale terminate must leave the process running"
        );

        let exited = terminate(target, 1, Duration::from_secs(3)).expect("terminate child");
        assert!(exited, "child should exit within the wait");
        let status = child.wait().expect("reap child");
        assert_eq!(status.code(), Some(1));
    }

    #[test]
    fn terminate_wait_conversion_and_outcome() {
        assert_eq!(wait_ms(Duration::ZERO), 0);
        assert_eq!(wait_ms(Duration::from_micros(500)), 0);
        assert_eq!(wait_ms(Duration::from_millis(1_500)), 1_500);
        // Exactly u32::MAX ms must not become INFINITE, and neither must
        // anything larger.
        assert_eq!(
            wait_ms(Duration::from_millis(u64::from(u32::MAX))),
            u32::MAX - 1
        );
        assert_eq!(wait_ms(Duration::MAX), u32::MAX - 1);

        assert_eq!(classify_wait(WAIT_OBJECT_0), Some(true));
        assert_eq!(classify_wait(WAIT_TIMEOUT), Some(false));
        assert_eq!(classify_wait(windows::Win32::Foundation::WAIT_FAILED), None);
    }

    #[test]
    fn inspect_and_command_line_read_current_process() {
        let me = ProcessId::from_pid(std::process::id()).expect("open current process");
        let page = page_size();
        let mut buf = vec![1u8; crate::utils::mb_to_bytes(32)];

        // The cap test trims this same process in parallel, so re-touch and
        // retry until the private pages are resident again instead of
        // asserting on a single racy sample.
        let mut metrics = inspect(me).expect("inspect current process");
        for _ in 0..10 {
            for b in buf.iter_mut().step_by(page) {
                *b = b.wrapping_add(1);
            }
            std::hint::black_box(&buf);
            metrics = inspect(me).expect("inspect current process");
            if metrics.private_working_set_mb.is_some_and(|mb| mb >= 8.0) {
                break;
            }
        }
        drop(buf);

        assert!(metrics.working_set_mb > 0.0);
        // Absolute ceiling pins the MiB scale: a wrong divisor (KiB or raw
        // bytes) would scale all three fields together and pass the
        // relative asserts below, but blow past this bound.
        assert!(
            metrics.working_set_mb < 1024.0,
            "test process working set {:.2} MB is implausibly large; \
             unit conversion is likely wrong",
            metrics.working_set_mb
        );
        let private_ws = metrics
            .private_working_set_mb
            .expect("private working set reported on current Windows");
        let private_commit = metrics
            .private_mb
            .expect("private commit reported on current Windows");
        assert!(
            private_ws >= 8.0,
            "expected touched 32 MB private allocation to show in private \
             working set, got {private_ws:.2} MB"
        );
        assert!(
            private_ws <= metrics.working_set_mb + 1.0,
            "private working set {private_ws:.2} MB cannot exceed total \
             working set {:.2} MB",
            metrics.working_set_mb
        );
        assert!(
            private_commit >= private_ws,
            "private commit {private_commit:.2} MB cannot be below private \
             working set {private_ws:.2} MB"
        );

        let cmd = command_line(me).expect("read current command line");
        assert!(!cmd.is_empty());
    }

    #[test]
    fn cap_trim_limits_and_release_cycle() {
        let _guard = own_working_set();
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

        // Grow back well above the 24 MB floor, then trim before pinning:
        // EmptyWorkingSet empties the working set regardless of a hard
        // floor, so the sequence is trim first, apply limits after.
        release(me).expect("release before limits");
        touch_all(&mut buf, 3);
        let regrown = working_set_mb(me).expect("ws regrown before limits");

        empty_working_set(me).expect("empty_working_set before limits");
        let trimmed = working_set_mb(me).expect("ws after trim before limits");

        set_working_set_limits(me, 24, 24).expect("set_working_set_limits");

        touch_all(&mut buf, 4);
        let while_pinned = working_set_mb(me).expect("ws while pinned");

        release(me).expect("release");
        touch_all(&mut buf, 5);
        let after_release = working_set_mb(me).expect("ws after release");

        // The public pin entry point runs the whole sequence live: trim,
        // then hard floor and ceiling at 24 MB.
        let pin_outcome = pin_working_set(me, 24, true).expect("pin_working_set");
        touch_all(&mut buf, 6);
        let while_pin_fn = working_set_mb(me).expect("ws while pinned via pin_working_set");

        release(me).expect("release after pin_working_set");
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
            trimmed <= 8.0 && trimmed < regrown,
            "expected trim from {regrown:.2} MB to empty the working set \
             (control trim: {after_trim:.2} MB), got {trimmed:.2} MB"
        );
        // Touching the whole 48 MB buffer after pinning must refault up to
        // near the floor but not past the ceiling: below 18 MB would mean
        // pages never came back, above 30 MB a broken ceiling.
        assert!(
            (18.0..=30.0).contains(&while_pinned),
            "expected 24 MB hard limits to hold while touching 48 MB after \
             trimming to {trimmed:.2} MB, got {while_pinned:.2} MB"
        );
        assert!(
            after_release >= 35.0 && after_release > while_pinned + 10.0,
            "expected release to allow expansion: capped={while_capped:.2} MB, released={after_release:.2} MB"
        );
        assert_eq!(pin_outcome.trim, PinTrim::Trimmed);
        assert!(
            pin_outcome.pin_error.is_none(),
            "expected pin_working_set to pin without fallback, got {pin_outcome:?}"
        );
        assert!(
            (18.0..=30.0).contains(&while_pin_fn),
            "expected pin_working_set(24, trim) to hold while touching 48 MB, \
             got {while_pin_fn:.2} MB"
        );
    }
}
