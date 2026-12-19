// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 yanlvl99

use crate::role::{MatchRule, RoleConfig, SubLabelRule, is_principal};

#[derive(Debug, Clone, PartialEq, Eq)]
struct RoleDefinition {
    name: String,
    rule: MatchRule,
    sub_labels: Vec<SubLabelRule>,
    config: Option<RoleConfig>,
}

/// Result of classifying a process against an [`AppProfile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification<'a> {
    /// Matched role name (e.g. `"Main"`, `"Renderer"`, `"Utility"`).
    pub role: &'a str,
    /// Optional sub-label extracted from the command line (e.g. `"#6"`, `"network"`).
    pub sub_label: Option<String>,
    /// Stable PID-free key: `"{role}:{sub_label}"` when a sub-label is present, otherwise `role`.
    pub identity: String,
    /// Limits and management policy for the matched role, or `None` for a
    /// classification-only profile that carries no limits.
    pub config: Option<&'a RoleConfig>,
    /// `true` when the command line carries no `--type` switch: the
    /// Chromium principal process, as opposed to a spawned child type.
    /// This is not tree-rootness — an orphan helper whose parent is gone
    /// is a tree root but still carries `--type`, and the principal
    /// holding an audio session classifies as `Audio`, not `Main`, while
    /// staying principal. An empty or unreadable command line does not
    /// count as principal, so an orphan helper whose command line could
    /// not be read cannot mask a tray-hidden main window.
    pub is_main: bool,
}

/// Ordered set of rules describing how to classify a target executable's processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppProfile {
    exe_name: String,
    roles: Vec<RoleDefinition>,
    fallback_name: String,
    fallback_config: Option<RoleConfig>,
}

impl AppProfile {
    /// Starts building a custom profile for `exe_name` (e.g. `"Chrome.exe"`).
    pub fn builder(exe_name: impl Into<String>) -> AppProfileBuilder {
        AppProfileBuilder {
            exe_name: exe_name.into(),
            roles: Vec::new(),
            fallback_name: "Helper".to_string(),
            fallback_config: Some(RoleConfig::new(4, 48)),
        }
    }

    /// Profile for a single-process application where every process maps to `"Main"`.
    pub fn single(exe_name: impl Into<String>, config: RoleConfig) -> Self {
        Self::builder(exe_name)
            .role("Main", MatchRule::IsRoot, config)
            .fallback("Main", config)
            .build()
    }

    /// Preset for Chromium, Electron, and CEF applications (Chrome, Edge, Discord, Spotify, VS Code).
    ///
    /// Rules are evaluated in order: active audio (`Audio`), the audio-service
    /// tokens (`Audio`), root process (`Main`), `--type=renderer`
    /// (`Renderer:#<id>`, or `Renderer:ext` for `--extension-process` without a
    /// client id), `--type=gpu-process` (`GPU`), `--type=utility`
    /// (`Utility:<service>`), `crashpad` (`Crashpad`), and fallback (`Helper`).
    /// Flag patterns match any spacing around `=`.
    pub fn chromium(exe_name: impl Into<String>) -> Self {
        Self::builder(exe_name)
            .role("Audio", MatchRule::IsAudio, RoleConfig::new(25, 60))
            .role(
                "Audio",
                MatchRule::cmd_contains("audio.mojom.audioservice"),
                RoleConfig::new(25, 60),
            )
            .role(
                "Audio",
                MatchRule::cmd_contains("--utility-sub-type=audio"),
                RoleConfig::new(25, 60),
            )
            .role(
                "Audio",
                MatchRule::cmd_contains("audio-service"),
                RoleConfig::new(25, 60),
            )
            .role("Main", MatchRule::IsRoot, RoleConfig::new(4, 38))
            .role_with_subs(
                "Renderer",
                MatchRule::cmd_contains("--type=renderer"),
                [
                    SubLabelRule::flag_value("--renderer-client-id", "#"),
                    SubLabelRule::constant("--extension-process", "ext"),
                ],
                RoleConfig::new(4, 52),
            )
            .role(
                "GPU",
                MatchRule::cmd_contains("--type=gpu-process"),
                RoleConfig::new(4, 52),
            )
            .role_with_sub(
                "Utility",
                MatchRule::cmd_contains("--type=utility"),
                SubLabelRule::flag_head("--utility-sub-type", '.'),
                RoleConfig::new(4, 48),
            )
            .role(
                "Crashpad",
                MatchRule::cmd_contains("crashpad"),
                RoleConfig::new(4, 16),
            )
            .fallback("Helper", RoleConfig::new(4, 48))
            .build()
    }

    /// Target executable file name (e.g. `"Chrome.exe"`).
    pub fn exe_name(&self) -> &str {
        &self.exe_name
    }

    /// Drops every role's limits, keeping only classification: for callers
    /// that own the limit policy and only need role, sub-label, and identity
    /// from a preset such as [`AppProfile::chromium`].
    pub fn classification_only(mut self) -> Self {
        for def in &mut self.roles {
            def.config = None;
        }
        self.fallback_config = None;
        self
    }

    /// Classifies a process against the profile's rules in registration order.
    ///
    /// Returns the first matching rule, or the fallback role if none match.
    pub fn classify(&self, cmd: &str, is_root: bool, is_audio: bool) -> Classification<'_> {
        let is_main = is_principal(cmd);
        for def in &self.roles {
            if def.rule.matches(cmd, is_root, is_audio) {
                let sub_label = def.sub_labels.iter().find_map(|rule| rule.extract(cmd));
                let identity = match &sub_label {
                    Some(sub) => format!("{}:{sub}", def.name),
                    None => def.name.clone(),
                };
                return Classification {
                    role: &def.name,
                    sub_label,
                    identity,
                    config: def.config.as_ref(),
                    is_main,
                };
            }
        }

        Classification {
            role: &self.fallback_name,
            sub_label: None,
            identity: self.fallback_name.clone(),
            config: self.fallback_config.as_ref(),
            is_main,
        }
    }
}

/// Builder for constructing an [`AppProfile`] with custom role rules.
#[derive(Debug, Clone)]
pub struct AppProfileBuilder {
    exe_name: String,
    roles: Vec<RoleDefinition>,
    fallback_name: String,
    fallback_config: Option<RoleConfig>,
}

impl AppProfileBuilder {
    /// Appends a role rule. Earlier rules take precedence during [`AppProfile::classify`].
    pub fn role(self, name: impl Into<String>, rule: MatchRule, config: RoleConfig) -> Self {
        self.push_role(name, rule, Vec::new(), Some(config))
    }

    /// Appends a role rule that also extracts a sub-label via `sub_label`.
    pub fn role_with_sub(
        self,
        name: impl Into<String>,
        rule: MatchRule,
        sub_label: SubLabelRule,
        config: RoleConfig,
    ) -> Self {
        self.role_with_subs(name, rule, [sub_label], config)
    }

    /// Appends a role rule whose sub-label is the first of `sub_labels` that
    /// extracts one, so a value-derived label can fall back to a constant
    /// marker label. Internal: only the preset needs the cascade.
    fn role_with_subs(
        self,
        name: impl Into<String>,
        rule: MatchRule,
        sub_labels: impl IntoIterator<Item = SubLabelRule>,
        config: RoleConfig,
    ) -> Self {
        self.push_role(name, rule, sub_labels.into_iter().collect(), Some(config))
    }

    fn push_role(
        mut self,
        name: impl Into<String>,
        rule: MatchRule,
        sub_labels: Vec<SubLabelRule>,
        config: Option<RoleConfig>,
    ) -> Self {
        self.roles.push(RoleDefinition {
            name: name.into(),
            rule,
            sub_labels,
            config,
        });
        self
    }

    /// Sets the fallback role used when no rule matches (defaults to `"Helper"` with `4..=48` MB).
    pub fn fallback(mut self, name: impl Into<String>, config: RoleConfig) -> Self {
        self.fallback_name = name.into();
        self.fallback_config = Some(config);
        self
    }

    /// Finishes building the [`AppProfile`].
    pub fn build(self) -> AppProfile {
        AppProfile {
            exe_name: self.exe_name,
            roles: self.roles,
            fallback_name: self.fallback_name,
            fallback_config: self.fallback_config,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_preset_classification() {
        let profile = AppProfile::chromium("app.exe");

        let main = profile.classify("app.exe", true, false);
        assert_eq!(main.identity, "Main");
        assert_eq!(main.config.expect("preset config").max_mb, 38);

        let audio = profile.classify("app.exe --type=renderer", true, true);
        assert_eq!(audio.identity, "Audio");
        assert_eq!(audio.config.expect("preset config").min_mb, 25);

        let renderer = profile.classify(
            "app.exe --type=renderer --renderer-client-id=6",
            false,
            false,
        );
        assert_eq!(renderer.role, "Renderer");
        assert_eq!(renderer.sub_label.as_deref(), Some("#6"));
        assert_eq!(renderer.identity, "Renderer:#6");

        let utility = profile.classify(
            "app.exe --type=utility --utility-sub-type=network.mojom.NetworkService",
            false,
            false,
        );
        assert_eq!(utility.identity, "Utility:network");

        let gpu = profile.classify("app.exe --type=gpu-process", false, false);
        assert_eq!(gpu.identity, "GPU");

        let crashpad = profile.classify("app.exe --type=crashpad-handler", false, false);
        assert_eq!(crashpad.identity, "Crashpad");

        let fallback = profile.classify("app.exe --something-else", false, false);
        assert_eq!(fallback.identity, "Helper");
    }

    #[test]
    fn single_preset_and_unmanaged_role() {
        let cfg = RoleConfig::new(8, 64).with_initial_mb(32).unmanaged();
        let profile = AppProfile::single("game.exe", cfg);
        let class = profile.classify("game.exe", true, false);
        assert_eq!(class.identity, "Main");
        let config = class.config.expect("single config");
        assert_eq!(config.initial_mb, 32);
        assert!(!config.managed);
    }

    #[test]
    fn chromium_audio_service_flag_and_custom_builder() {
        let chromium = AppProfile::chromium("app.exe");
        let audio = chromium.classify(
            "app.exe --type=utility --utility-sub-type=audio.mojom.AudioService",
            false,
            false,
        );
        assert_eq!(audio.identity, "Audio");
        assert_eq!(audio.config.expect("preset config").min_mb, 25);

        let custom = AppProfile::builder("custom.exe")
            .role(
                "Worker",
                MatchRule::cmd_contains("--worker"),
                RoleConfig::new(8, 32),
            )
            .fallback("Idle", RoleConfig::new(4, 16))
            .build();
        assert_eq!(custom.exe_name(), "custom.exe");
        assert_eq!(
            custom
                .classify("custom.exe --worker", false, false)
                .identity,
            "Worker"
        );
        assert_eq!(custom.classify("custom.exe", false, false).identity, "Idle");
    }

    #[test]
    fn chromium_spaced_flags_audio_tokens_and_extension_renderer() {
        let profile = AppProfile::chromium("Spotify.exe");

        // Spaced flag spellings classify like the compact ones.
        assert_eq!(
            profile
                .classify(
                    "Spotify.exe --type = renderer --renderer-client-id = 7",
                    false,
                    false
                )
                .identity,
            "Renderer:#7"
        );
        assert_eq!(
            profile
                .classify("Spotify.exe --type = gpu-process", false, false)
                .identity,
            "GPU"
        );
        assert_eq!(
            profile
                .classify(
                    "Spotify.exe --type = utility --utility-sub-type = network.mojom.NetworkService",
                    false,
                    false
                )
                .identity,
            "Utility:network"
        );

        // The audio-service tokens classify Audio without a live session.
        for cmd in [
            "Spotify.exe --type=utility --utility-sub-type=audio",
            "Spotify.exe --type = utility --utility-sub-type = audio",
            "Spotify.exe --audio-service",
        ] {
            assert_eq!(
                profile.classify(cmd, false, false).identity,
                "Audio",
                "{cmd}"
            );
        }

        // Extension renderer without a client id is `ext`; with one, the id
        // wins; a plain renderer stays unlabeled.
        assert_eq!(
            profile
                .classify(
                    "Spotify.exe --type=renderer --extension-process",
                    false,
                    false
                )
                .identity,
            "Renderer:ext"
        );
        assert_eq!(
            profile
                .classify(
                    "Spotify.exe --type=renderer --extension-process --renderer-client-id=7",
                    false,
                    false
                )
                .identity,
            "Renderer:#7"
        );
        assert_eq!(
            profile
                .classify("Spotify.exe --type=renderer", false, false)
                .identity,
            "Renderer"
        );

        // Flag matching is ASCII case-insensitive, constant marker included.
        assert_eq!(
            profile
                .classify("Spotify.exe --TYPE=RENDERER", false, false)
                .identity,
            "Renderer"
        );
        assert_eq!(
            profile
                .classify("Spotify.exe --Type = Renderer", false, false)
                .identity,
            "Renderer"
        );
        assert_eq!(
            profile
                .classify(
                    "Spotify.exe --type=renderer --EXTENSION-PROCESS",
                    false,
                    false
                )
                .identity,
            "Renderer:ext"
        );
    }
    #[test]
    fn classification_only_profiles_carry_no_limits() {
        // Preset stripped of limits: same classification, no config anywhere.
        let preset = AppProfile::chromium("Spotify.exe").classification_only();
        for cmd in [
            "Spotify.exe",
            "Spotify.exe --type=utility --utility-sub-type=audio",
            "Spotify.exe --type=renderer --extension-process",
            "Spotify.exe --something-else",
        ] {
            let class = preset.classify(cmd, cmd == "Spotify.exe", false);
            assert_eq!(class.config, None, "{cmd}");
        }
        assert_eq!(
            preset
                .classify(
                    "Spotify.exe --type=renderer --extension-process",
                    false,
                    false
                )
                .identity,
            "Renderer:ext"
        );

        // A custom builder profile stripped the same way, fallback included.
        let custom = AppProfile::builder("custom.exe")
            .role_with_sub(
                "Worker",
                MatchRule::cmd_contains("--worker"),
                SubLabelRule::flag_value("--worker-id", "#"),
                RoleConfig::new(8, 32),
            )
            .role("Main", MatchRule::IsRoot, RoleConfig::new(4, 38))
            .fallback("Idle", RoleConfig::new(4, 16))
            .build()
            .classification_only();
        let worker = custom.classify("custom.exe --worker --worker-id=3", false, false);
        assert_eq!(worker.identity, "Worker:#3");
        assert_eq!(worker.config, None);
        assert_eq!(custom.classify("custom.exe", true, false).identity, "Main");
        let idle = custom.classify("custom.exe", false, false);
        assert_eq!(idle.identity, "Idle");
        assert_eq!(idle.config, None);
    }

    #[test]
    fn is_main_is_principal_not_tree_root() {
        let profile = AppProfile::chromium("Spotify.exe");

        // The principal carries no `--type`, even while holding audio.
        assert!(profile.classify("Spotify.exe", true, false).is_main);
        let audio_main = profile.classify("Spotify.exe", true, true);
        assert_eq!(audio_main.identity, "Audio");
        assert!(audio_main.is_main);

        // An orphan helper is a tree root (and classifies Main by the
        // IsRoot rule) but is not the principal.
        let orphan = profile.classify("Spotify.exe --type=renderer", true, false);
        assert_eq!(orphan.identity, "Main");
        assert!(!orphan.is_main);

        // Spaced spellings are child types too; a longer flag is not.
        assert!(
            !profile
                .classify("Spotify.exe --type = gpu-process", false, false)
                .is_main
        );
        assert!(
            !profile
                .classify("Spotify.exe --type utility", false, false)
                .is_main
        );
        assert!(
            profile
                .classify("Spotify.exe --type-foo=bar", true, false)
                .is_main
        );
        assert!(
            !profile
                .classify("Spotify.exe --TYPE=renderer", false, false)
                .is_main
        );

        // An unreadable command line degrades to empty: not principal, so
        // an orphan helper cannot mask a tray-hidden main window.
        assert!(!profile.classify("", false, false).is_main);
        assert!(!profile.classify("   ", false, false).is_main);
    }
}
