// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

//! Low-level Windows primitives for process discovery,
//! [working-set](https://learn.microsoft.com/en-us/windows/win32/procthread/process-working-set) limits,
//! system memory availability, window state classification, and
//! [WASAPI](https://learn.microsoft.com/en-us/windows/win32/coreaudio/wasapi) audio sessions.

pub mod audio;
pub mod discovery;
pub mod error;
pub mod memory;
pub mod process;
pub mod utils;
pub mod window;

pub use audio::active_audio_pids;
pub use discovery::{ProcessDiscovery, ProcessInfo, find_by_name};
pub use error::{Error, Result};
pub use memory::{MemoryAvailability, MemoryWatcher, SystemMemory, system_memory};
pub use process::{
    PinOutcome, PinTrim, ProcessId, ProcessMetrics, cap, command_line, empty_working_set,
    image_path, inspect, pin_working_set, release, set_working_set_limits, terminate,
    working_set_mb,
};
pub use window::{
    WindowCandidate, WindowState, classify_windows, find_windows, foreground_pid, window_state,
};
