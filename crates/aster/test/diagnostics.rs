use super::*;

struct Blocked {
    entered: Sender<()>,
    resume: Option<crossbeam_channel::Receiver<()>>,
    data: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl Write for Blocked {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(resume) = self.resume.take() {
            self.entered.send(()).unwrap();
            resume.recv().unwrap();
        }
        self.data.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[test]
fn blocked_diagnostic_sink_does_not_block_frame() {
    let (entered, waiting) = bounded(1);
    let (release, resume) = bounded(1);
    let data: Arc<std::sync::Mutex<Vec<u8>>> = Arc::default();
    let sink = Blocked { entered, resume: Some(resume), data: data.clone() };
    let (mut writer, guard) = spawn(move || sink).unwrap();
    writer.write_all(b"first\n").unwrap();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    for i in 0..1000 { writer.write_all(format!("{i}\n").as_bytes()).unwrap(); }
    assert_eq!(writer.tx.len(), CAPACITY);
    writer.write_all(&vec![0; MAX_RECORD + 1]).unwrap();
    assert_eq!(writer.dropped.load(Ordering::Acquire), 1001 - CAPACITY as u64);
    release.send(()).unwrap();
    drop(guard);
    let bytes = data.lock().unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.starts_with("first\nDropped 745 diagnostic records\n"));
    let records: Vec<usize> = text.lines().skip(2).map(|s| s.parse().unwrap()).collect();
    assert_eq!(records, (0..CAPACITY).collect::<Vec<_>>());
}
