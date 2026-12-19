// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

/// Working-set limits and management policy for a single process role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleConfig {
    /// Minimum allowed cap in megabytes.
    pub min_mb: u32,
    /// Maximum allowed cap in megabytes.
    pub max_mb: u32,
    /// Initial cap applied when capping a process of this role, in megabytes.
    pub initial_mb: u32,
    /// Whether this role should be managed by callers.
    pub managed: bool,
}

impl RoleConfig {
    /// Creates a managed `RoleConfig` with `initial_mb` set to `max_mb`.
    ///
    /// # Panics
    ///
    /// Panics if `min_mb == 0` or `max_mb < min_mb`.
    pub const fn new(min_mb: u32, max_mb: u32) -> Self {
        assert!(min_mb >= 1, "min_mb must be at least 1");
        assert!(max_mb >= min_mb, "max_mb must be greater or equal min_mb");
        Self {
            min_mb,
            max_mb,
            initial_mb: max_mb,
            managed: true,
        }
    }

    /// Non-panicking version of [`RoleConfig::new`]. Returns `None` if `min_mb == 0` or `max_mb < min_mb`.
    pub const fn try_new(min_mb: u32, max_mb: u32) -> Option<Self> {
        if min_mb == 0 || max_mb < min_mb {
            return None;
        }
        Some(Self {
            min_mb,
            max_mb,
            initial_mb: max_mb,
            managed: true,
        })
    }

    /// Overrides the initial cap in megabytes.
    ///
    /// # Panics
    ///
    /// Panics if `initial_mb` is outside `self.min_mb..=self.max_mb`.
    pub const fn with_initial_mb(mut self, initial_mb: u32) -> Self {
        assert!(
            initial_mb >= self.min_mb && initial_mb <= self.max_mb,
            "initial_mb must be within min_mb..=max_mb"
        );
        self.initial_mb = initial_mb;
        self
    }

    /// Marks this role as unmanaged so batch actions skip matching processes.
    pub const fn unmanaged(mut self) -> Self {
        self.managed = false;
        self
    }
}

/// Condition evaluated against a process to decide whether it belongs to a role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchRule {
    /// Matches when the process owns an active audio session.
    IsAudio,
    /// Matches the root process of the application's process tree.
    IsRoot,
    /// Matches when the command line contains the given substring (ASCII case-insensitive).
    /// A `--flag=value` pattern instead matches that flag with any spacing
    /// around `=` (or a space instead of `=`), and the flag's value only has
    /// to start with `value`, so `--utility-sub-type=audio` also matches
    /// `--utility-sub-type = audio.mojom.AudioService`. Every occurrence of
    /// the flag is tested, so a repeated flag matches if any occurrence does.
    CmdContains(String),
    /// Matches unconditionally.
    Any,
}

impl MatchRule {
    /// Shorthand for [`MatchRule::CmdContains`].
    pub fn cmd_contains(pattern: impl Into<String>) -> Self {
        Self::CmdContains(pattern.into())
    }

    /// Evaluates the rule against a process's command line and flags.
    pub fn matches(&self, cmd: &str, is_root: bool, is_audio: bool) -> bool {
        match self {
            Self::IsAudio => is_audio,
            Self::IsRoot => is_root,
            Self::CmdContains(pattern) => cmd_contains(cmd, pattern),
            Self::Any => true,
        }
    }
}

/// Rule for deriving a PID-free sub-label from a process's command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubLabelRule {
    /// Extracts a flag's value and prepends `prefix` (for example, `--renderer-client-id=6` -> `#6`).
    FlagValue { flag: String, prefix: String },
    /// Extracts a flag's value and takes the lowercased segment before `separator`
    /// (for example, `--utility-sub-type=network.mojom.NetworkService` -> `network`).
    FlagHead { flag: String, separator: char },
    /// Yields the fixed `label` when `marker` appears in the command line
    /// (ASCII case-insensitive), for processes identified by a marker flag
    /// rather than a value (for example, `--extension-process` -> `ext`).
    Constant { marker: String, label: String },
}

impl SubLabelRule {
    /// Shorthand for [`SubLabelRule::FlagValue`].
    pub fn flag_value(flag: impl Into<String>, prefix: impl Into<String>) -> Self {
        Self::FlagValue {
            flag: flag.into(),
            prefix: prefix.into(),
        }
    }

    /// Shorthand for [`SubLabelRule::FlagHead`].
    pub fn flag_head(flag: impl Into<String>, separator: char) -> Self {
        Self::FlagHead {
            flag: flag.into(),
            separator,
        }
    }

    /// Shorthand for [`SubLabelRule::Constant`].
    pub fn constant(marker: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Constant {
            marker: marker.into(),
            label: label.into(),
        }
    }

    /// Extracts the sub-label from `cmd`, or returns `None` if the flag is absent or empty.
    pub fn extract(&self, cmd: &str) -> Option<String> {
        match self {
            Self::FlagValue { flag, prefix } => {
                let value = extract_flag_value(cmd, flag)?;
                Some(format!("{prefix}{value}"))
            }
            Self::FlagHead { flag, separator } => {
                let value = extract_flag_value(cmd, flag)?;
                let head = value.split(*separator).next().unwrap_or("").trim();
                (!head.is_empty()).then(|| head.to_ascii_lowercase())
            }
            Self::Constant { marker, label } => cmd
                .to_ascii_lowercase()
                .contains(&marker.to_ascii_lowercase())
                .then(|| label.clone()),
        }
    }
}

fn cmd_contains(cmd: &str, pattern: &str) -> bool {
    if let Some((flag, value)) = pattern.split_once('=') {
        let (flag, value) = (flag.trim(), value.trim());
        if flag.starts_with("--") && !flag.contains(char::is_whitespace) && !value.is_empty() {
            // A repeated flag matches if any occurrence does, like the
            // substring matching this replaced.
            return flag_occurrences(cmd, flag)
                .into_iter()
                .flatten()
                .any(|actual| {
                    actual
                        .to_ascii_lowercase()
                        .starts_with(&value.to_ascii_lowercase())
                });
        }
    }
    cmd.to_ascii_lowercase()
        .contains(&pattern.to_ascii_lowercase())
}

/// Values of every occurrence of `flag` in `cmd`, in order. An occurrence
/// is the flag followed by `=` or whitespace (any spacing around the `=`,
/// or a space instead of it), so `--type-foo` is not an occurrence of
/// `--type`. The value is `None` when the switch carries none (`--type=`
/// at the end of the command line).
fn flag_occurrences(cmd: &str, flag: &str) -> Vec<Option<String>> {
    let lower = cmd.to_ascii_lowercase();
    let lower_flag = flag.to_ascii_lowercase();
    let mut occurrences = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = lower[search_from..].find(&lower_flag) {
        let after_flag = search_from + offset + lower_flag.len();
        search_from = after_flag;
        let rest = &cmd[after_flag..];
        if !rest.starts_with(|c: char| c == '=' || c.is_whitespace()) {
            continue;
        }
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let token = rest.split_whitespace().next().map(|t| t.trim_matches('"'));
        occurrences.push(token.filter(|t| !t.is_empty()).map(str::to_string));
    }
    occurrences
}

/// The first occurrence's value: sub-label extraction stays
/// first-occurrence, unlike [`cmd_contains`].
fn extract_flag_value(cmd: &str, flag: &str) -> Option<String> {
    flag_occurrences(cmd, flag).into_iter().next().flatten()
}

/// `true` when `cmd` carries no `--type` switch: the Chromium principal
/// process, as opposed to a spawned child type (renderer, GPU, utility),
/// which always carries one. An empty or whitespace-only command line —
/// what an unreadable one degrades to — is not principal: an orphan helper
/// whose command line could not be read must not join the principal set
/// and mask a tray-hidden main window. With no principal identified, the
/// window-state pick falls back to every candidate.
pub(crate) fn is_principal(cmd: &str) -> bool {
    !cmd.trim().is_empty() && flag_occurrences(cmd, "--type").is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_rules() {
        let renderer = MatchRule::cmd_contains("--type=renderer");
        assert!(renderer.matches("app.exe --TYPE=Renderer --extra", false, false));
        assert!(!renderer.matches("app.exe --type=gpu-process", false, false));
        assert!(MatchRule::IsRoot.matches("app.exe", true, false));
        assert!(!MatchRule::IsRoot.matches("app.exe", false, false));
        assert!(MatchRule::IsAudio.matches("app.exe", false, true));
        assert!(MatchRule::Any.matches("", false, false));

        // Flag patterns tolerate any spacing around `=`, and the value
        // only has to be a prefix of the flag's actual value.
        let renderer = MatchRule::cmd_contains("--type=renderer");
        assert!(renderer.matches("app.exe --type = renderer", false, false));
        assert!(renderer.matches("app.exe --type= renderer", false, false));
        assert!(renderer.matches("app.exe --type =renderer", false, false));
        assert!(renderer.matches("app.exe --type renderer", false, false));
        assert!(!renderer.matches("app.exe --type = gpu-process", false, false));
        let audio = MatchRule::cmd_contains("--utility-sub-type=audio");
        assert!(audio.matches(
            "app.exe --type=utility --utility-sub-type = audio.mojom.AudioService",
            false,
            false
        ));
        assert!(!audio.matches(
            "app.exe --type=utility --utility-sub-type=network.mojom.NetworkService",
            false,
            false
        ));

        // A repeated flag matches on any occurrence, not just the first,
        // and a longer flag sharing the prefix does not block the real one.
        assert!(renderer.matches("app.exe --type=gpu-process --type=renderer", false, false));
        assert!(audio.matches(
            "app.exe --utility-sub-type=network.mojom.NetworkService --utility-sub-type=audio",
            false,
            false
        ));
        assert!(renderer.matches("app.exe --type-foo=renderer --type=renderer", false, false));
        assert!(!renderer.matches("app.exe --type-foo=renderer", false, false));
        assert!(!renderer.matches("app.exe --type=gpu-process --type=utility", false, false));
    }

    #[test]
    fn sub_label_extraction() {
        let renderer = SubLabelRule::flag_value("--renderer-client-id", "#");
        assert_eq!(
            renderer.extract("app.exe --type=renderer --renderer-client-id=6"),
            Some("#6".to_string())
        );
        assert_eq!(
            renderer.extract("app.exe --renderer-client-id 12"),
            Some("#12".to_string())
        );
        assert_eq!(renderer.extract("app.exe --type=renderer"), None);

        let utility = SubLabelRule::flag_head("--utility-sub-type", '.');
        assert_eq!(
            utility.extract("app.exe --utility-sub-type=network.mojom.NetworkService"),
            Some("network".to_string())
        );
        assert_eq!(utility.extract("app.exe --type=utility"), None);

        let ext = SubLabelRule::constant("--extension-process", "ext");
        assert_eq!(
            ext.extract("app.exe --type=renderer --extension-process"),
            Some("ext".to_string())
        );
        assert_eq!(ext.extract("app.exe --type=renderer"), None);
    }

    #[test]
    fn role_config_try_new_validates_bounds() {
        assert_eq!(RoleConfig::try_new(0, 10), None);
        assert_eq!(RoleConfig::try_new(20, 10), None);
        let cfg = RoleConfig::try_new(4, 32).expect("valid bounds");
        assert_eq!(cfg.min_mb, 4);
        assert_eq!(cfg.max_mb, 32);
        assert_eq!(cfg.initial_mb, 32);
        assert!(cfg.managed);
    }

    #[test]
    #[should_panic(expected = "min_mb must be at least 1")]
    fn role_config_new_panics_on_zero_min() {
        let _ = RoleConfig::new(0, 10);
    }

    #[test]
    #[should_panic(expected = "max_mb must be greater or equal min_mb")]
    fn role_config_new_panics_on_min_greater_that_max() {
        let _ = RoleConfig::new(10, 7);
    }

    #[test]
    #[should_panic(expected = "initial_mb must be within min_mb..=max_mb")]
    fn role_config_with_initial_out_of_range_panics() {
        let _ = RoleConfig::new(8, 32).with_initial_mb(64);
    }
}
