# memleash

[Português (BR)](https://github.com/yanlvl99/memleash/blob/main/README.pt-BR.md) · [API Docs](https://yanlvl99.github.io/memleash/)

Control Windows [process working-set](https://learn.microsoft.com/en-us/windows/win32/procthread/process-working-set) limits from Rust.

`memleash` finds a running app's processes, classifies them by command-line flags or active [WASAPI](https://learn.microsoft.com/en-us/windows/win32/coreaudio/wasapi) audio sessions, checks window state (foreground, background, minimized, tray-hidden), and caps, trims, or releases their working sets after verifying each process's creation time against PID reuse.

> Windows 10/11 only. Requires Rust Edition 2024.

## Usage

Add `memleash` from git (not published to crates.io yet):

```toml
[dependencies]
memleash = { git = "https://github.com/yanlvl99/memleash" }
```

Cap `Chrome.exe` while it is not in the foreground, trim its working set, then release it back to Windows default soft limits (50 / 345 pages per [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex)):

```rust
use memleash::{AppProfile, WindowState, scan};

fn main() -> memleash::Result<()> {
    let profile = AppProfile::chromium("Chrome.exe");
    let snap = scan(&profile)?;

    if snap.window_state != WindowState::Foreground {
        let report = snap.cap_all(true);
        println!(
            "capped={}, skipped={}, failed={}",
            report.succeeded,
            report.skipped,
            report.failures.len()
        );

        // Restore Windows default soft limits
        let released = snap.release_all();
        println!(
            "released={}, failed={}",
            released.succeeded,
            released.failures.len()
        );
    }

    Ok(())
}
```

For a hard floor and ceiling on one process, [`set_working_set_limits(id, min_mb, max_mb)`](https://yanlvl99.github.io/memleash/memleash/fn.set_working_set_limits.html) pins both — `min_mb == max_mb` pins a single size (ceiling is then `min_mb` plus 16 pages). [`pin_working_set(id, limit_mb, trim_first)`](https://yanlvl99.github.io/memleash/memleash/fn.pin_working_set.html) does the whole sequence — trim first (an explicit trim empties regardless of the floor), then pin, with a ceiling-only fallback if pinning fails with a Win32 error. [`release`](https://yanlvl99.github.io/memleash/memleash/fn.release.html) restores the defaults.

[`inspect`](https://yanlvl99.github.io/memleash/memleash/fn.inspect.html) also reports private working set and private commit, `None` on Windows builds without `PROCESS_MEMORY_COUNTERS_EX2` support. Discovery counts unreadable matches in [`AppSnapshot::skipped_processes`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#structfield.skipped_processes) / [`ProcessDiscovery::skipped`](https://yanlvl99.github.io/memleash/memleash/struct.ProcessDiscovery.html#structfield.skipped); an enumeration failure is an error, not an empty result.

For non-Chromium apps, build a custom profile with [`AppProfile::builder`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.builder) ([`MatchRule`](https://yanlvl99.github.io/memleash/memleash/enum.MatchRule.html), [`SubLabelRule`](https://yanlvl99.github.io/memleash/memleash/enum.SubLabelRule.html), [`RoleConfig`](https://yanlvl99.github.io/memleash/memleash/struct.RoleConfig.html)) or use [`AppProfile::single`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.single) for single-process apps. If the caller owns the limit policy, [`classification_only()`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.classification_only) keeps the preset's roles without its limits.

## Workspace crates

| Crate | What it does |
| --- | --- |
| [`memleash`](https://yanlvl99.github.io/memleash/memleash/index.html) | Re-exports `memleash-win32` and `memleash-profiles`; adds [`scan()`](https://yanlvl99.github.io/memleash/memleash/fn.scan.html), [`AppSnapshot`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html), and batch actions ([`cap_all`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#method.cap_all), [`empty_all`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#method.empty_all), [`release_all`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#method.release_all)). |
| [`memleash-win32`](https://yanlvl99.github.io/memleash/memleash_win32/index.html) | Win32/WDK/COM calls: [`cap`](https://yanlvl99.github.io/memleash/memleash/fn.cap.html), [`set_working_set_limits`](https://yanlvl99.github.io/memleash/memleash/fn.set_working_set_limits.html), [`pin_working_set`](https://yanlvl99.github.io/memleash/memleash/fn.pin_working_set.html), [`empty_working_set`](https://yanlvl99.github.io/memleash/memleash/fn.empty_working_set.html), [`release`](https://yanlvl99.github.io/memleash/memleash/fn.release.html), [`inspect`](https://yanlvl99.github.io/memleash/memleash/fn.inspect.html), [`command_line`](https://yanlvl99.github.io/memleash/memleash/fn.command_line.html), [`image_path`](https://yanlvl99.github.io/memleash/memleash/fn.image_path.html), [`terminate`](https://yanlvl99.github.io/memleash/memleash/fn.terminate.html), [`find_by_name`](https://yanlvl99.github.io/memleash/memleash/fn.find_by_name.html), [`window_state`](https://yanlvl99.github.io/memleash/memleash/fn.window_state.html), [`active_audio_pids`](https://yanlvl99.github.io/memleash/memleash/fn.active_audio_pids.html), [`system_memory`](https://yanlvl99.github.io/memleash/memleash/fn.system_memory.html), [`MemoryWatcher`](https://yanlvl99.github.io/memleash/memleash/struct.MemoryWatcher.html). |
| [`memleash-profiles`](https://yanlvl99.github.io/memleash/memleash_profiles/index.html) | Role matching, flag-based sub-identities (`Renderer:#6`, `Utility:network`), and [`AppProfile`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html) presets. No Win32 dependency. |

## Examples

```powershell
cargo run --example inspect
cargo run --example inspect -- Chrome.exe
cargo run --example cap_cycle -- Chrome.exe
```

## Contributing & Security

- See [CONTRIBUTING.md](https://github.com/yanlvl99/memleash/blob/main/CONTRIBUTING.md) for bug reports, workflow, and code standards.
- Report security vulnerabilities privately via [SECURITY.md](https://github.com/yanlvl99/memleash/blob/main/SECURITY.md).
- Participation follows [CODE_OF_CONDUCT.md](https://github.com/yanlvl99/memleash/blob/main/CODE_OF_CONDUCT.md).

## License

Licensed under [MPL-2.0](https://github.com/yanlvl99/memleash/blob/main/LICENSE).

---

Made with love and care ♥
