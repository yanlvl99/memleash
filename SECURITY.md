# Security Policy

[Português (BR)](https://github.com/yanlvl99/memleash/blob/main/SECURITY.pt-BR.md)

## Supported Versions

`memleash` is under active pre-`1.0` development. Security fixes are applied only to the `main` branch and the latest release (once published).

| Version | Supported |
| --- | --- |
| `main` (current) | Yes |

## Scope

`memleash` interacts directly with Windows process and memory APIs (`OpenProcess`, `ReadProcessMemory` on remote PEBs, `SetProcessWorkingSetSizeEx`, `EmptyWorkingSet`, DWM, and WASAPI COM). Relevant security reports include:

- Soundness bugs or undefined behavior in `unsafe` blocks (FFI, pointer casts, handle lifetimes, `Send`/`Sync` invariants).
- Bypass or race conditions in PID-reuse verification (`ProcessId` creation-time checks) that could cause `memleash` to modify an unintended process.
- Memory corruption or crashes triggered by malformed remote process memory (such as PEB command-line reads).

Out of scope: Windows privilege boundaries themselves (`memleash` runs with the caller's own user token and does not elevate privileges).

## Reporting a Vulnerability

Do not open a public issue or pull request for security vulnerabilities.

Report them privately through [GitHub Private Vulnerability Reporting](https://github.com/yanlvl99/memleash/security/advisories/new) (**Security → Advisories → Report a vulnerability**).

Include in your report:

- Affected crate/file path and commit or version.
- Steps to reproduce or a minimal Rust test case.
- Impact and, if known, a suggested fix.
