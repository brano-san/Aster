use super::*;

#[derive(Default)]
struct Sink {
    writes: Vec<String>,
    cancel: Option<Progress>,
}

impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.writes.push(std::str::from_utf8(data).unwrap().to_owned());
        if self.writes.len() == 2 { self.cancel.take(); }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[test]
fn chunks_follow_characters_and_cancel_balances_the_paste_markers() {
    let (job, progress) = PasteJob::new(Arc::new("aб界🙂z".into()), false, 2, Duration::ZERO);
    let mut sink = Sink::default();
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes, ["aб", "界🙂", "z"]);
    assert_eq!(progress.fraction(), Some(1.0));
    drop(job);
    assert_eq!(progress.fraction(), None);
    let (job, progress) = PasteJob::new(Arc::new("aб界🙂z".into()), true, 2, Duration::from_secs(60));
    let mut sink = Sink { cancel: Some(progress), ..Sink::default() };
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes, ["\x1b[200~", "aб", "\x1b[201~"]);
}

#[test]
fn delayed_chunks_preserve_marks_variation_selectors_and_joined_emoji() {
    let (job, _progress) = PasteJob::new(Arc::new("xA\u{301}👩\u{200d}🔬⚙\u{fe0f}z".into()), false, 2, Duration::ZERO);
    let mut sink = Sink::default();
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes, ["x", "A\u{301}", "👩\u{200d}🔬", "⚙\u{fe0f}", "z"]);
}

#[test]
fn shared_paste_keeps_brackets_and_cancellation_local_to_the_recipient() {
    use crate::app::{App, Effect};
    use crate::config::Config;
    use crate::keymap::Action;
    use crate::profile::Profile;
    let mut config = Config::default();
    config.terminal.warn_on_multiline_paste = false;
    config.terminal.large_paste_warning_kib = 0;
    let mut app = App::new(config, vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}));
    app.set_viewport(1000, 700, 1.0);
    for i in 0..3 {
        app.open_default_tab();
        let id = app.focused_pane().unwrap();
        app.panes.get_mut(&id).unwrap().pending = None;
        if i == 1 { app.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h"); }
    }
    app.run(Action::BroadcastToAllTabs);
    let text = "α\r\n".repeat(THRESHOLD) + "z";
    app.paste(text);
    let jobs: Vec<_> = app.take_effects().into_iter().filter_map(|effect| match effect {
        Effect::StreamPaste { pane, job } => Some((pane, job)),
        _ => None,
    }).collect();
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|(_, job)| Arc::ptr_eq(&job.text, &jobs[0].1.text)));
    assert_eq!(jobs.iter().filter(|(_, job)| job.bracketed).count(), 1);
    let cancelled = jobs.iter().find(|(_, job)| !job.bracketed).unwrap().0;
    app.panes.get_mut(&cancelled).unwrap().paste_progress.clear();
    let payload = "α\r".repeat(THRESHOLD) + "z";
    for (pane, job) in jobs {
        let mut bytes = Vec::new();
        job.send(&mut bytes).unwrap();
        if pane == cancelled { assert!(bytes.is_empty()); }
        else if job.bracketed { assert_eq!(bytes, format!("\x1b[200~{payload}\x1b[201~").as_bytes()); }
        else { assert_eq!(bytes, payload.as_bytes()); }
    }
}

#[test]
fn giant_cluster_bounds_each_write_and_balances_cancellation() {
    let source = Arc::new(format!("a{}", "\u{301}".repeat(131072)));
    let mut peaks = Vec::new();
    for remote in [None, Some(88)] {
        let (mut job, _progress) = PasteJob::new(source.clone(), true, 1, Duration::ZERO);
        job.remote_pane = remote;
        let mut sink = Sink::default();
        job.send(&mut sink).unwrap();
        let max = sink.writes.iter().map(String::len).max().unwrap();
        peaks.push(max);
        if let Some(id) = remote {
            let encoded: Vec<_> = [b"\x1b[200~".as_slice(), source.as_bytes(), b"\x1b[201~"].into_iter()
                .flat_map(|bytes| aster_vt::multiplexer::input(id, bytes)).collect();
            assert_eq!(sink.writes.concat().as_bytes(), encoded);
        } else {
            assert_eq!(sink.writes.concat(), format!("\x1b[200~{source}\x1b[201~"));
        }
    }
    assert_eq!(peaks, [65536, 1556]);
    let (job, progress) = PasteJob::new(source, true, 1, Duration::ZERO);
    let mut sink = Sink { cancel: Some(progress), ..Default::default() };
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes.len(), 3);
    assert_eq!(sink.writes.last().unwrap(), "\x1b[201~");
}

#[test]
fn short_paste_reuses_clean_payload_with_mixed_brackets() {
    use crate::app::{App, Effect};
    use crate::config::Config;
    use crate::profile::Profile;
    let mut app = App::new(Config::default(), vec![Profile::new("local:a","A","shell",&[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.config.terminal.trim_whitespace_on_paste = true;
    let pane = app.focused_pane().unwrap();
    app.panes.get_mut(&pane).unwrap().pending = None;
    let mut batch = Batch::new("a\r\nb  ", 0, 0);
    batch.send_with_mode(&mut app, pane, aster_vt::TermMode::empty());
    let payload = batch.payload.clone().unwrap();
    batch.send_with_mode(&mut app, pane, aster_vt::TermMode::BRACKETED_PASTE);
    assert!(Arc::ptr_eq(&payload, batch.payload.as_ref().unwrap()));
    let writes: Vec<_> = app.take_effects().into_iter().filter_map(|e| match e {
        Effect::Write { bytes, .. } => Some(bytes),
        _ => None,
    }).collect();
    assert_eq!(writes, [b"a\rb".to_vec(), b"\x1b[200~a\rb\x1b[201~".to_vec()]);
}
