use super::*;

impl<P: Platform> Handler<P> {
    pub(super) fn export(&mut self, id: WindowId, pane: PaneId, save: impl FnOnce(&State<P>, aster_core::app::Shared, aster_core::app::Wake)) {
        let Some(state) = self.windows.get_mut(&id) else { return };
        let Some(terminal) = state.app.terminal(pane).cloned() else { return };
        if !self.exports.start(pane, state.flow.completion(), |wake| save(state, terminal, wake)) {
            state.app.extension_action(aster_core::extensions::Action::Notify(aster_core::i18n::t("Please wait…").into()));
        }
    }

    pub(super) fn copy_raw_output(&self, window: &Win<P>, pane: PaneId) {
        let id = window.id();
        if let Some((raw, mask)) = self.windows.get(&id).and_then(|s| Some((s.output.get(&pane)?, s.app.output_patterns()))) {
            let mut data = raw.snapshot();
            if let Some(mask) = mask { mask.mask_bytes(&mut data); }
            window.set_clipboard_text(&aster_core::debug_output::escape(&data));
        }
    }

    pub(super) fn load_debug_view(&self, id: WindowId, source: aster_core::debug_output::Source, size: aster_vt::Size, options: aster_vt::Options) {
        let events = self.store_events.clone();
        let result = std::thread::Builder::new().name("aster-debug-replay".into()).spawn(move || {
            events.post(StoreEvent::DebugViewer(id, crate::session::load_debug_view(source, size, options).map_err(|e| e.to_string())));
        });
        if let Err(error) = result { self.store_events.post(StoreEvent::DebugViewer(id, Err(error.to_string()))); }
    }

    pub(super) fn open_text(&self, id: WindowId, name: String, text: String) {
        let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
        let name = if safe.is_empty() { "export.txt".to_owned() } else { safe };
        self.store_events.export(id, self.config_dir(), "aster-export", name, move |dir, name| {
            crate::export_file::create(&dir.join("exports"), name, |file| file.write_all(text.as_bytes()))
        });
    }

    pub(super) fn open_diagnostics(&self, id: WindowId) {
        let memory = self.windows.get(&id).and_then(|w| w.app.focused_terminal()).map_or(0, |t| t.lock().image_memory());
        let marks = self.windows.get(&id).and_then(|w| w.app.active_ssh_marks());
        self.store_events.export(id, self.config_dir(), "aster-diagnostics", "diagnostics.txt".into(), move |dir, name| {
            let (mut report, _) = crate::doctor::report::<P>();
            report.push_str(&format!("\nActive pane image memory: {memory} bytes\n"));
            if let Some(marks) = marks { report.push_str(if marks { "\nSSH shell marks: seen\n" } else { "\nSSH shell marks: not seen\n" }); }
            let path = dir.join(name);
            std::fs::write(&path, report).map(|()| path)
        });
    }

    pub(super) fn export_finished(&mut self, id: WindowId, name: String, result: Result<PathBuf, String>) {
        match result {
            Ok(path) => self.store_events.open::<P>(id, &path.to_string_lossy()),
            Err(error) => {
                tracing::error!("{name}: {error}");
                if let Some(state) = self.windows.get_mut(&id) { state.app.export_failed(&name, &error); }
            }
        }
    }
}
