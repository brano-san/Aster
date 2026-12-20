use crate::app::{App, Effect};
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Value { Literal(String), Vault { vault: String }, Command { command: String } }

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    pub name: String,
    pub vars: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shell { Posix, Fish, PowerShell, Cmd }

impl Shell {
    pub fn from_command(command: &str) -> Self {
        match aster_proto::quote::shell_kind(command) {
            aster_proto::quote::ShellKind::PowerShell => Self::PowerShell,
            aster_proto::quote::ShellKind::Cmd => Self::Cmd,
            _ if command.rsplit(['/', '\\']).next().is_some_and(|n| n.eq_ignore_ascii_case("fish") || n.eq_ignore_ascii_case("fish.exe")) => Self::Fish,
            _ => Self::Posix,
        }
    }

    pub fn literal(self, name: &str, value: &str) -> Option<String> {
        if !valid_name(name) || !valid_value(value) { return None; }
        Some(match self {
            Self::Posix => format!("export {name}='{}'", value.replace('\'', "'\\''")),
            Self::Fish => format!("set -gx {name} '{}'", value.replace('\\', "\\\\").replace('\'', "\\'")),
            Self::PowerShell => format!("$env:{name} = '{}'", value.replace('\'', "''")),
            Self::Cmd if value.contains(['"', '%', '!']) => return None,
            Self::Cmd => format!("set \"{name}={value}\""),
        })
    }

    pub fn read(self, name: &str, marker: &str) -> Option<String> {
        Some(match self {
            Self::Posix => format!(" printf '%s' '{marker}'; IFS= read -rs {name} && export {name}"),
            Self::Fish => format!(" read -s --prompt-str '{marker}' {name}; and set -gx {name} \"${name}\""),
            Self::PowerShell => format!("$env:{name} = [System.Net.NetworkCredential]::new('', (Read-Host '{marker}' -AsSecureString)).Password"),
            Self::Cmd => return None,
        })
    }

    pub fn separator(self) -> &'static str { if self == Self::Cmd { " & " } else { "; " } }
}

pub fn valid_value(s: &str) -> bool { s.len() <= 65536 && !s.chars().any(char::is_control) }

fn valid_name(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_') && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Set {
    pub fn valid(&self) -> bool {
        !self.name.trim().is_empty() && !self.vars.is_empty() && self.vars.iter().all(|(name, value)| valid_name(name) && match value {
            Value::Literal(s) => valid_value(s),
            Value::Vault { vault } => !vault.trim().is_empty(),
            Value::Command { command } => !command.trim().is_empty() && !command.chars().any(char::is_control),
        })
    }
}

impl App {
    pub(crate) fn pick_env_set(&mut self) {
        if self.config.env_sets.is_empty() { return self.output_notice(crate::i18n::t("No environment sets configured")); }
        if let Some(pane) = self.focused_pane() { self.open_overlay(OverlayKind::EnvSets(pane)); }
    }

    pub(crate) fn env_picks(&self, pane: PaneId) -> Vec<Pick> {
        let Some(revision) = self.panes.get(&pane).map(|p| p.generation) else { return Vec::new() };
        self.config.env_sets.iter().enumerate().map(|(i,set)| Pick { label: set.name.clone(), value: i.to_string(), action: crate::overlay::PickAction::Environment(crate::ui_target::Target { id: i, revision }), ..Default::default() }).collect()
    }

    pub(crate) fn apply_env_set(&mut self, pane: PaneId, target: crate::ui_target::Target<usize>) {
        if !self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::EnvSets(pane)) { return; }
        self.overlay = None;
        let Some(p) = self.panes.get(&pane) else { return self.env_set_failed() };
        let Some(set) = target.resolve(&p.generation).and_then(|&i| self.config.env_sets.get(i)) else {
            return self.output_notice(crate::i18n::t("Session changed. Select the environment set again."));
        };
        if !set.valid() { return self.env_set_failed(); }
        let shell = if p.profile.ssh.is_some() || p.profile.is_wsl() {
            Shell::from_command(p.status.program.as_deref().unwrap_or("sh"))
        } else { Shell::from_command(&p.profile.command) };
        if shell == Shell::Cmd && set.vars.values().any(|v| matches!(v, Value::Vault { .. })) {
            return self.output_notice(crate::i18n::t("This shell cannot read vault values silently"));
        }
        if set.vars.values().all(|v| matches!(v, Value::Literal(_))) && !p.terminal.lock().at_shell_prompt() {
            return self.output_notice(crate::i18n::t("Apply the environment set at a shell prompt"));
        }
        if !self.env_target(pane, p.generation) { return self.env_set_failed(); }
        self.effects.push(Effect::ApplyEnvSet { pane, generation: p.generation, shell, set: set.clone() });
        self.dirty = true;
    }

    pub fn env_target(&self, pane: PaneId, generation: u64) -> bool {
        self.panes.get(&pane).is_some_and(|p| p.generation == generation && !p.profile.viewer && !p.disconnected && p.exited.is_none() && {
            let vt = p.terminal.lock();
            !vt.shell_integrated() || vt.at_shell_prompt()
        })
            && !self.pane_connecting(pane) && self.cli_send_policy(pane, false).is_some() && self.mux_source(pane).is_none()
    }

    pub fn env_set_failed(&mut self) { self.output_notice(crate::i18n::t("Could not apply the environment set")); }
}

#[cfg(test)]
#[path = "../test/env_sets.rs"]
mod tests;
