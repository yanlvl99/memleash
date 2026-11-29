# Contributing to memleash

[Português (BR)](https://github.com/yanlvl99/memleash/blob/main/CONTRIBUTING.pt-BR.md)

## Reporting bugs and suggesting features

You do not need to write code to contribute:

- **Bugs:** open a [Bug Report](https://github.com/yanlvl99/memleash/issues/new?template=bug_report.md) with your Windows version, target app, and reproduction steps.
- **Ideas:** open a [Feature Request](https://github.com/yanlvl99/memleash/issues/new?template=feature_request.md).
- **Security issues:** do not open a public issue; follow [SECURITY.md](https://github.com/yanlvl99/memleash/blob/main/SECURITY.md).

## Contributing code

### Requirements

- Windows 10 or Windows 11 (x64 or ARM64).
- Stable [Rust](https://www.rust-lang.org/) toolchain via [rustup](https://rustup.rs/) supporting [Edition 2024](https://doc.rust-lang.org/edition-guide/rust-2024/).
- [Git](https://git-scm.com/).

### Workflow

This repository follows [GitHub Flow](https://docs.github.com/en/get-started/using-github/github-flow):

1. [Fork](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/working-with-forks/fork-a-repo) [yanlvl99/memleash](https://github.com/yanlvl99/memleash) on GitHub and clone your fork:

   ```powershell
   git clone https://github.com/<your-username>/memleash.git
   cd memleash
   ```

2. Create a branch from `main` following [Conventional Branch](https://conventional-branch.github.io/) (`feat/`, `fix/`, `test/`, `docs/`, `refactor/`, `chore/`, `ci/`):

   ```powershell
   git checkout -b feat/short-description
   ```

3. Run the examples if you want to test against a live app:

   ```powershell
   cargo run --example inspect
   cargo run --example cap_cycle -- chrome.exe
   ```

   *(Note: the live WASAPI test in `memleash-win32` requires an active audio render device on your machine.)*

4. Push your branch to your fork and open a pull request targeting `main`, filling out the PR template.

### Before opening a pull request

Run the same checks enforced by CI:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
$env:RUSTDOCFLAGS="-D warnings"; cargo doc --workspace --no-deps --locked
```

Keep PRs focused on a single change. If you plan a larger refactor or public API break, open an [issue](https://github.com/yanlvl99/memleash/issues) first to align on the design.

### Code standards

- **`unsafe` code:** keep `unsafe` blocks isolated in `memleash-win32` whenever possible. Every new `unsafe` block or `unsafe impl` must explain its invariants in a `// SAFETY:` comment and be backed by tests.
- **License header:** every new `.rs` file must start with `// SPDX-License-Identifier: MPL-2.0` ([SPDX specification](https://spdx.dev/learn/handling-license-info/)).
- **Documentation:** document new public items with [rustdoc](https://doc.rust-lang.org/rustdoc/) (`///`), including `# Errors` on fallible functions and `# Panics` on functions that can panic. Link to official [Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/) pages when referencing specific Win32/DWM/WASAPI behavior or constants.
- **Commits:** use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `test:`, `docs:`, `refactor:`, `chore:`, `ci:`).

## Licensing

By submitting a contribution to this repository, you agree that your work is licensed under [MPL-2.0](https://github.com/yanlvl99/memleash/blob/main/LICENSE).

## Code of conduct

Participation in this repository is governed by [CODE OF CONDUCT](https://github.com/yanlvl99/memleash/blob/main/CODE_OF_CONDUCT.md).
