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
    let (job, progress) = PasteJob::new("aб界🙂z".into(), false, 2, Duration::ZERO);
    let mut sink = Sink::default();
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes, ["aб", "界🙂", "z"]);
    assert_eq!(progress.fraction(), Some(1.0));
    drop(job);
    assert_eq!(progress.fraction(), None);
    let (job, progress) = PasteJob::new("aб界🙂z".into(), true, 2, Duration::from_secs(60));
    let mut sink = Sink { cancel: Some(progress), ..Sink::default() };
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes, ["\x1b[200~", "aб", "\x1b[201~"]);
}

#[test]
fn delayed_chunks_preserve_marks_variation_selectors_and_joined_emoji() {
    let (job, _progress) = PasteJob::new("xA\u{301}👩\u{200d}🔬⚙\u{fe0f}z".into(), false, 2, Duration::ZERO);
    let mut sink = Sink::default();
    job.send(&mut sink).unwrap();
    assert_eq!(sink.writes, ["x", "A\u{301}", "👩\u{200d}🔬", "⚙\u{fe0f}", "z"]);
}
