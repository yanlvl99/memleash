// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 yanlvl99

use std::collections::HashSet;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::Interface;

use crate::error::{Error, Result};

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(Error::Win32 {
                operation: "CoInitializeEx",
                source: hr.into(),
            })
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// Returns the PIDs currently owning an `AudioSessionStateActive`
/// [WASAPI](https://learn.microsoft.com/en-us/windows/win32/coreaudio/wasapi) render session.
///
/// # Errors
///
/// Returns [`Error::Win32`] if COM initialization, `MMDeviceEnumerator` creation,
/// or endpoint enumeration fails.
pub fn active_audio_pids() -> Result<HashSet<u32>> {
    let _com = ComGuard::init()?;

    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
    .map_err(|source| Error::Win32 {
        operation: "CoCreateInstance(MMDeviceEnumerator)",
        source,
    })?;

    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.map_err(
        |source| Error::Win32 {
            operation: "EnumAudioEndpoints",
            source,
        },
    )?;

    let device_count = unsafe { devices.GetCount() }.map_err(|source| Error::Win32 {
        operation: "IMMDeviceCollection::GetCount",
        source,
    })?;

    let mut pids = HashSet::new();

    for i in 0..device_count {
        let Ok(device) = (unsafe { devices.Item(i) }) else {
            continue;
        };
        let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) })
        else {
            continue;
        };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
            continue;
        };
        let Ok(count) = (unsafe { sessions.GetCount() }) else {
            continue;
        };

        for j in 0..count {
            let Ok(control) = (unsafe { sessions.GetSession(j) }) else {
                continue;
            };
            let Ok(state) = (unsafe { control.GetState() }) else {
                continue;
            };
            if state != AudioSessionStateActive {
                continue;
            }
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if let Ok(pid) = unsafe { control2.GetProcessId() }
                && pid != 0
            {
                pids.insert(pid);
            }
        }
    }

    Ok(pids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_audio_pids_returns_ok_without_zero_pid() {
        let pids = active_audio_pids().expect("active_audio_pids");
        assert!(!pids.contains(&0));
    }

    #[test]
    fn active_audio_pids_tracks_live_render_session_and_ignores_silent_process() {
        use std::process::{Child, Command, Stdio};
        use std::thread;
        use std::time::{Duration, Instant};

        use windows::Win32::Media::Audio::{AUDCLNT_SHAREMODE_SHARED, IAudioClient, eMultimedia};
        use windows::Win32::System::Com::CoTaskMemFree;

        struct ChildGuard(Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let _com = ComGuard::init().expect("COM init");
        let my_pid = std::process::id();
        assert!(!active_audio_pids().expect("before start").contains(&my_pid));

        let silent_child = ChildGuard(
            Command::new("cmd.exe")
                .args(["/C", "ping", "-n", "30", "127.0.0.1"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn silent child"),
        );
        let child_pid = silent_child.0.id();

        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .expect("MMDeviceEnumerator");
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .expect("default render audio endpoint");
        let client: IAudioClient =
            unsafe { device.Activate(CLSCTX_ALL, None) }.expect("activate IAudioClient");

        let format = unsafe { client.GetMixFormat() }.expect("GetMixFormat");
        let init_res =
            unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None) };
        unsafe { CoTaskMemFree(Some(format.cast())) };
        init_res.expect("IAudioClient::Initialize");

        unsafe { client.Start() }.expect("IAudioClient::Start");

        let deadline = Instant::now() + Duration::from_millis(500);
        let during = loop {
            let pids = active_audio_pids().expect("during start");
            if pids.contains(&my_pid) || Instant::now() >= deadline {
                break pids;
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert!(
            during.contains(&my_pid),
            "expected current PID {my_pid} in active audio PIDs: {during:?}"
        );
        assert!(
            !during.contains(&child_pid),
            "silent child PID {child_pid} should not be in active audio PIDs: {during:?}"
        );

        unsafe { client.Stop() }.expect("IAudioClient::Stop");
        drop(client);

        let deadline = Instant::now() + Duration::from_millis(500);
        let after = loop {
            let pids = active_audio_pids().expect("after stop");
            if !pids.contains(&my_pid) || Instant::now() >= deadline {
                break pids;
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert!(
            !after.contains(&my_pid),
            "expected current PID {my_pid} to leave active audio PIDs after Stop: {after:?}"
        );
    }
}
