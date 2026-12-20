use crate::app::{App, TOAST};
use crate::i18n::{t, tf};
use crate::keymap::Action;
use crate::notices::Toast;
use crate::overlay::Pick;
use serde::{Deserialize, Serialize};

pub(crate) const MACRO: &str = "macro:";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Macro {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum MacroStep {
    Simple(String),
    Action { action: String, #[serde(rename = "timeout-ms", default, skip_serializing_if = "Option::is_none")] timeout: Option<u64> },
    Output { #[serde(rename = "wait-output")] pattern: String, #[serde(rename = "timeout-ms", default, skip_serializing_if = "Option::is_none")] timeout: Option<u64> },
    Prompt { #[serde(rename = "wait-prompt")] enabled: bool, #[serde(rename = "timeout-ms", default, skip_serializing_if = "Option::is_none")] timeout: Option<u64> },
    Confirm { confirm: String },
}

impl From<&str> for MacroStep { fn from(value: &str) -> Self { Self::Simple(value.into()) } }

impl MacroStep {
    pub(crate) fn text(&self) -> &str {
        match self { Self::Simple(s) | Self::Action { action: s, .. } | Self::Output { pattern: s, .. } | Self::Confirm { confirm: s } => s, Self::Prompt { .. } => "" }
    }

    pub(crate) fn substitute(&self, replace: impl FnOnce(&str) -> String) -> Self {
        match self {
            Self::Simple(s) => Self::Simple(replace(s)),
            Self::Action { action, timeout } => Self::Action { action: replace(action), timeout: *timeout },
            Self::Output { pattern, timeout } => Self::Output { pattern: replace(pattern), timeout: *timeout },
            Self::Confirm { confirm } => Self::Confirm { confirm: replace(confirm) },
            step => step.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum WaitPattern {
    Compiled(std::sync::Arc<regex::bytes::Regex>),
    Validated(String),
}

impl WaitPattern {
    pub(crate) fn ready(self) -> regex::bytes::Regex {
        match self {
            Self::Compiled(regex) => (*regex).clone(),
            Self::Validated(pattern) => regex::bytes::Regex::new(&pattern).expect("validated macro pattern"),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Step {
    Action(Action, u64),
    Text(String),
    Output(WaitPattern, u64),
    Prompt(u64),
    Confirm(String),
}

pub(crate) fn parse_steps(steps: &[MacroStep]) -> Result<Vec<Step>, String> {
    const MAX_PROGRAMS: usize = 8;
    let mut programs = std::collections::HashMap::<&str, std::sync::Arc<regex::bytes::Regex>>::new();
    steps.iter().map(|step| {
        let (step, timeout) = match step {
            MacroStep::Simple(step) => (step, 30_000),
            MacroStep::Action { action, timeout } => (action, timeout.unwrap_or(30_000)),
            MacroStep::Output { pattern, timeout } => {
                let program = if let Some(program) = programs.get(pattern.as_str()) {
                    WaitPattern::Compiled(program.clone())
                } else {
                    let regex = regex::bytes::Regex::new(pattern).map_err(|e| tf("Invalid macro wait pattern: {error}", &[("error", &e.to_string())]))?;
                    if programs.len() < MAX_PROGRAMS {
                        let program = std::sync::Arc::new(regex);
                        programs.insert(pattern, program.clone());
                        WaitPattern::Compiled(program)
                    } else { WaitPattern::Validated(pattern.clone()) }
                };
                return Ok(Step::Output(program, timeout.unwrap_or(30_000)));
            }
            MacroStep::Prompt { enabled: true, timeout } => return Ok(Step::Prompt(timeout.unwrap_or(30_000))),
            MacroStep::Prompt { enabled: false, .. } => return Err(t("A macro prompt wait requires wait-prompt = true").into()),
            MacroStep::Confirm { confirm } => return Ok(Step::Confirm(confirm.clone())),
        };
        if let Some(text) = step.strip_prefix("text:") {
            Ok(Step::Text(text.to_owned()))
        } else {
            let id = step.trim();
            match Action::from_id(id) {
                Some(Action::RunMacro(_)) => Err(tf("Macros cannot run other macros: {step}", &[("step", id)])),
                Some(action) => Ok(Step::Action(action, timeout)),
                None => Err(tf("Unknown command in macro: {step}", &[("step", id)])),
            }
        }
    }).collect()
}

impl Macro {
    pub fn wait_errors(&self) -> impl Iterator<Item = String> + '_ {
        self.steps.iter().filter_map(|step| match step {
            MacroStep::Output { pattern, .. } if !pattern.contains("{{") => regex::bytes::Regex::new(pattern).err().map(|error| error.to_string()),
            MacroStep::Prompt { enabled: false, .. } => Some(t("A macro prompt wait requires wait-prompt = true").into()),
            _ => None,
        })
    }
}

impl App {
    pub(crate) fn macro_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.config.macros.iter().enumerate().filter(|(_, m)| !m.name.trim().is_empty() && !m.steps.is_empty()).map(|(index, m)| Pick {
            label: m.name.clone(),
            source_label: format!("{} {}", m.name, m.steps.iter().map(MacroStep::text).collect::<Vec<_>>().join(" ")),
            hint: t("Run macro").into(),
            value: format!("{MACRO}{index}"),
            action: crate::overlay::PickAction::Macro(crate::ui_target::Target { id: index, revision: self.macro_revision }),
            ..Pick::default()
        })
    }

    pub(crate) fn choose_macro(&mut self, target: crate::ui_target::Target<usize>) {
        if let Some(&index) = target.resolve(&self.macro_revision) {
            self.overlay = None;
            self.dirty = true;
            return self.run_macro(index);
        }
        let rows = self.macro_picks().filter(|p| !self.config.palette.hidden_commands.contains(&p.value)).collect::<Vec<_>>();
        if let Some(overlay) = &mut self.overlay {
            let mut items = std::mem::take(&mut overlay.items);
            let is_macro = |p: &Pick| matches!(p.action, crate::overlay::PickAction::Macro(_));
            let start = items.iter().position(is_macro).unwrap_or(items.len());
            items.retain(|p| !is_macro(p));
            items.splice(start..start, rows);
            overlay.replace_results(items);
        }
        self.output_notice(t("Macros changed. Select again."));
    }

    pub(crate) fn run_macro(&mut self, index: usize) {
        let Some(steps) = self.config.macros.get(index).map(|m| m.steps.clone()) else { return };
        self.invoke_template(crate::parameters::Invocation::Macro(steps));
    }

    pub(crate) fn run_macro_steps(&mut self, steps: Vec<MacroStep>) {
        match parse_steps(&steps) {
            Ok(steps) => {
                self.overlay = None;
                self.start_macro_steps(steps);
            }
            Err(error) => {
                self.tab_toast = Some(Toast::new(error, self.clock(), TOAST, false));
                self.dirty = true;
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/macros.rs"]
mod tests;
