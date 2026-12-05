use crate::app::{App, TOAST};
use crate::config::Snippet;
use crate::i18n::{t, tf};
use crate::keys::paste_bytes;
use crate::overlay::Pick;
use aster_vt::TermMode;

const SNIPPET: &str = "snippet:";

impl App {
    pub(crate) fn snippet_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.config.snippets.iter().filter(|(name, snippet)| {
            !name.trim().is_empty() && !name.chars().any(char::is_control) && !snippet.text.trim().is_empty()
        }).map(|(name, snippet)| Pick {
            label: name.clone(),
            source_label: format!("{name} {} {}", snippet.tags.join(" "), snippet.text),
            hint: if snippet.tags.is_empty() { t("Paste snippet").into() } else { snippet.tags.join(", ") },
            value: format!("{SNIPPET}{name}"),
            ..Pick::default()
        })
    }

    pub(crate) fn choose_snippet(&mut self, value: &str, run: bool) -> bool {
        let Some(name) = value.strip_prefix(SNIPPET) else { return false };
        self.overlay = None;
        self.dirty = true;
        self.paste_snippet(name, run);
        true
    }

    pub(crate) fn paste_snippet(&mut self, name: &str, run: bool) {
        let Some(snippet) = self.config.snippets.get(name) else { return };
        self.invoke_template(crate::parameters::Invocation::Paste { text: snippet.text.clone(), run });
    }

    pub(crate) fn paste_snippet_text(&mut self, text: &str, run: bool) {
        let Some(pane) = self.focused_pane().filter(|pane| {
            self.panes.get(pane).is_some_and(|p| p.exited.is_none()) && self.offered_pane().is_none() && !self.ssh_auth_active()
        }) else {
            self.toast(t("Focus a terminal pane to paste a snippet").to_owned(), TOAST);
            return;
        };
        let mode = self.paste_mode();
        let mut text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t')).collect();
        text.truncate(text.trim_end_matches(['\r', '\n']).len());
        if self.config.terminal.paste_newlines_as_spaces || !mode.contains(TermMode::BRACKETED_PASTE) {
            text = text.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ");
        }
        if !text.trim().is_empty() {
            let mut bytes = paste_bytes(&text, mode, self.config.terminal.trim_whitespace_on_paste);
            if run {
                bytes.push(b'\r');
                if mode.contains(TermMode::LINE_FEED_NEW_LINE) { bytes.push(b'\n'); }
            }
            self.write(pane, bytes);
        }
    }

    pub(crate) fn manage_snippets(&mut self) {
        self.open_settings();
        if let Some(page) = crate::settings::PAGES.iter().position(|page| *page == crate::settings::CONFIG_FILE) {
            self.show_settings_page(page);
        }
        self.toast(t("Edit the [snippets] entries in the config file").to_owned(), TOAST);
    }

    pub(crate) fn save_selection_as_snippet(&mut self) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let Some(text) = self.focused_terminal().and_then(|terminal| terminal.lock().selection_text()) else { return };
        let text = text.trim_matches(['\r', '\n']);
        if text.trim().is_empty() { return; }
        let base: String = text.lines().next().unwrap_or_default().trim().chars()
            .map(|c| if c.is_control() { ' ' } else { c }).take(60).collect();
        self.stop_copy_mode(false);
        self.open_overlay(crate::overlay::OverlayKind::SnippetName);
        if let Some(overlay) = self.overlay.as_mut() {
            overlay.snippet_text = Some(text.into());
            overlay.set_query(&base);
        }
    }

    pub(crate) fn submit_snippet_name(&mut self, value: &str) {
        let base = value.trim();
        if base.is_empty() || base.chars().any(char::is_control) { return; }
        if self.config.read_only() { return self.warn_read_only_config(); }
        let Some(text) = self.overlay.take().and_then(|overlay| overlay.snippet_text) else { return };
        let mut config = self.config.clone();
        let name = if config.snippets.contains_key(base) {
            (2..).map(|number| format!("{base} ({number})")).find(|name| !config.snippets.contains_key(name)).unwrap()
        } else {
            base.to_owned()
        };
        config.snippets.insert(name.clone(), Snippet { text, tags: Vec::new() });
        self.set_config(config);
        self.push_save_config();
        self.toast(tf("Saved snippet {name}", &[("name", &name)]), TOAST);
    }
}
