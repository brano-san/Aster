use crate::config::Config;
use crate::settings::{get, SettingsPage, SETTINGS};
use crate::sync_settings::Row;
use crate::ui_target::Target;
use toml::Value;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum InlineEdit {
    Setting { target: Target<&'static str, Option<Value>>, text: String },
    NewSyncSnapshot(String),
}

impl InlineEdit {
    pub fn setting(config: &Config, key: &'static str, text: String) -> Self {
        Self::Setting { target: Target { id: key, revision: get(config, key) }, text }
    }

    pub fn text(&self) -> &str {
        match self { Self::Setting { text, .. } | Self::NewSyncSnapshot(text) => text }
    }

    pub fn text_mut(&mut self) -> &mut String {
        match self { Self::Setting { text, .. } | Self::NewSyncSnapshot(text) => text }
    }

    fn matches(&self, page: &SettingsPage, item: usize) -> bool {
        match self {
            Self::Setting { target, .. } => SETTINGS.get(item).is_some_and(|s| s.key == target.id),
            Self::NewSyncSnapshot(_) => page.sync_row(item) == Some(Row::New),
        }
    }
}

impl SettingsPage {
    pub(crate) fn editing_current(&self) -> bool {
        self.editing.as_ref().is_some_and(|edit| self.shown.get(self.selected).is_some_and(|&item| edit.matches(self, item)))
    }

    pub(crate) fn restore_edit(&mut self) -> bool {
        let Some(edit) = &self.editing else { return false };
        let Some(at) = self.shown.iter().position(|&item| edit.matches(self, item)) else { return false };
        self.selected = at;
        true
    }
}

pub(crate) fn display_ids(items: &[Value]) -> String {
    let ids = items.iter().filter_map(Value::as_str).collect::<Vec<_>>();
    if ids.iter().any(|id| id.is_empty() || id.trim() != *id || id.contains(',') || id.starts_with('[')) {
        Value::Array(items.to_vec()).to_string()
    } else {
        ids.join(", ")
    }
}

pub(crate) fn string_array(text: &str) -> Option<Value> {
    let mut table = toml::from_str::<toml::Table>(&format!("items = {text}")).ok()?;
    if table.len() != 1 { return None; }
    table.remove("items").filter(|v| v.as_array().is_some_and(|items| items.iter().all(Value::is_str)))
}
