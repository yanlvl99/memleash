// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

use thiserror::Error;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND};
use windows::core::HRESULT;

/// Errors returned by Win32/WDK/COM operations in `memleash-win32`.
#[derive(Debug, Error)]
pub enum Error {
    /// `OpenProcess` failed for the given PID (for example, access denied).
    #[error("failed to open process {pid}: {source}")]
    OpenProcess {
        pid: u32,
        #[source]
        source: windows::core::Error,
    },

    /// The process no longer exists: it exited before it could be opened,
    /// or between identity verification and the operation. Nothing was
    /// changed, and there is nothing left to act on.
    #[error("process {pid} is gone")]
    ProcessGone { pid: u32 },

    /// The target PID now belongs to a different process whose creation time does not match.
    #[error("process PID {pid} was reused (expected creation time {expected}, got {actual})")]
    PidReused {
        pid: u32,
        expected: u64,
        actual: u64,
    },

    /// Caller passed an invalid memory limit (such as `0` MB).
    #[error("invalid memory limit: {0} MB")]
    InvalidLimit(u32),

    /// A Win32, WDK, or COM call failed.
    #[error("Win32 call '{operation}' failed: {source}")]
    Win32 {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

impl Error {
    /// `true` when the underlying Win32 failure is `ERROR_ACCESS_DENIED`:
    /// the process exists but this caller may not open or change it.
    pub fn is_access_denied(&self) -> bool {
        self.source_code() == Some(HRESULT::from_win32(ERROR_ACCESS_DENIED.0))
    }

    fn source_code(&self) -> Option<HRESULT> {
        match self {
            Self::OpenProcess { source, .. } | Self::Win32 { source, .. } => Some(source.code()),
            Self::ProcessGone { .. } | Self::PidReused { .. } | Self::InvalidLimit(_) => None,
        }
    }

    /// Maps an `OpenProcess` failure: a PID that does not exist reports
    /// `ERROR_INVALID_PARAMETER` or `ERROR_NOT_FOUND`, which is
    /// [`Error::ProcessGone`], not a generic open failure.
    pub(crate) fn from_open_process(pid: u32, source: windows::core::Error) -> Self {
        if is_gone_code(source.code()) {
            Self::ProcessGone { pid }
        } else {
            Self::OpenProcess { pid, source }
        }
    }

    /// Maps a failure of an operation on an identity-verified process:
    /// the same gone codes mean the process exited after verification.
    /// Callers only use this where the operation takes no caller-supplied
    /// parameters Windows could reject (or fixed, known-valid ones), so
    /// `ERROR_INVALID_PARAMETER` cannot mean a bad argument.
    pub(crate) fn from_verified_operation(
        pid: u32,
        operation: &'static str,
        source: windows::core::Error,
    ) -> Self {
        if is_gone_code(source.code()) {
            Self::ProcessGone { pid }
        } else {
            Self::Win32 { operation, source }
        }
    }
}

fn is_gone_code(code: HRESULT) -> bool {
    code == HRESULT::from_win32(ERROR_INVALID_PARAMETER.0)
        || code == HRESULT::from_win32(ERROR_NOT_FOUND.0)
}

/// Convenience `Result` alias using [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    fn win32(code: u32) -> windows::core::Error {
        windows::core::Error::from_hresult(HRESULT::from_win32(code))
    }

    #[test]
    fn gone_codes_map_to_process_gone_and_denied_is_typed() {
        for code in [ERROR_INVALID_PARAMETER.0, ERROR_NOT_FOUND.0] {
            assert!(matches!(
                Error::from_open_process(7, win32(code)),
                Error::ProcessGone { pid: 7 }
            ));
            assert!(matches!(
                Error::from_verified_operation(7, "SetProcessWorkingSetSizeEx", win32(code)),
                Error::ProcessGone { pid: 7 }
            ));
        }

        let denied = Error::from_open_process(7, win32(ERROR_ACCESS_DENIED.0));
        assert!(matches!(denied, Error::OpenProcess { pid: 7, .. }));
        assert!(denied.is_access_denied());

        let denied_op =
            Error::from_verified_operation(7, "EmptyWorkingSet", win32(ERROR_ACCESS_DENIED.0));
        assert!(matches!(denied_op, Error::Win32 { .. }));
        assert!(denied_op.is_access_denied());

        assert!(!Error::ProcessGone { pid: 7 }.is_access_denied());
        assert!(!Error::InvalidLimit(0).is_access_denied());
        assert!(!Error::from_open_process(7, win32(6)).is_access_denied());
    }
}
