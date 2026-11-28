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
    pub steps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Action(Action),
    Text(String),
}

pub(crate) fn parse_steps(steps: &[String]) -> Result<Vec<Step>, String> {
    steps.iter().map(|step| {
        if let Some(text) = step.strip_prefix("text:") {
            Ok(Step::Text(text.to_owned()))
        } else {
            let id = step.trim();
            match Action::from_id(id) {
                Some(Action::RunMacro(_)) => Err(tf("Macros cannot run other macros: {step}", &[("step", id)])),
                Some(action) => Ok(Step::Action(action)),
                None => Err(tf("Unknown command in macro: {step}", &[("step", id)])),
            }
        }
    }).collect()
}

impl App {
    pub(crate) fn macro_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.config.macros.iter().enumerate().filter(|(_, m)| !m.name.trim().is_empty() && !m.steps.is_empty()).map(|(index, m)| Pick {
            label: m.name.clone(),
            source_label: format!("{} {}", m.name, m.steps.join(" ")),
            hint: t("Run macro").into(),
            value: format!("{MACRO}{index}"),
            ..Pick::default()
        })
    }

    pub(crate) fn choose_macro(&mut self, value: &str) -> bool {
        let Some(index) = value.strip_prefix(MACRO).and_then(|index| index.parse::<usize>().ok()) else { return false };
        self.run_macro(index);
        true
    }

    pub(crate) fn run_macro(&mut self, index: usize) {
        let Some(steps) = self.config.macros.get(index).map(|m| m.steps.clone()) else { return };
        match parse_steps(&steps) {
            Ok(steps) => {
                self.overlay = None;
                for step in steps {
                    match step {
                        Step::Action(action) => self.run(action),
                        Step::Text(text) => self.write_focused(text.into_bytes()),
                    }
                }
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
