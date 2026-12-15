use super::*;

thread_local! {
    pub static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn source_retries_interruption_and_reports_io_error() {
    struct Flaky(u32);
    impl Access for Flaky {
        type Stream = Self;
        fn stream<'a>(&'a mut self, _: usize, _: &'a mut Active, _: &mut u64) -> io::Result<&'a mut Self> { Ok(self) }
    }
    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 => Err(io::ErrorKind::Interrupted.into()),
                2 => { buf.fill(42); Ok(buf.len()) }
                _ => Err(io::ErrorKind::PermissionDenied.into()),
            }
        }
    }
    impl Seek for Flaky {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> { panic!() }
    }
    let mut source = LocalFile { file: Flaky(0), position: 0, len: 2048, id: 3, window: Arc::default() };
    let mut bytes = [0; 1024];
    assert_eq!(source.read_at(0, &mut bytes), bytes.len());
    assert_eq!(bytes, [42; 1024]);
    assert_eq!(source.read_at(1024, &mut bytes), 0);
    let mut window = source.window.lock().unwrap();
    let (id, error) = window.take_error().unwrap();
    assert_eq!((id, error.kind()), (3, io::ErrorKind::PermissionDenied));
    assert!(window.take_error().is_none());
}

thread_local! {
    static HANDLES: Arc<()> = Arc::new(());
}

pub(super) struct Handle { pub file: std::fs::File, _live: Arc<()> }

impl Handle {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        Ok(Self { file: std::fs::File::open(path)?, _live: HANDLES.with(Arc::clone) })
    }

}

impl std::ops::Deref for Handle {
    type Target = std::fs::File;
    fn deref(&self) -> &Self::Target { &self.file }
}

impl Read for Handle {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { self.file.read(buf) }
}

impl Seek for Handle {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> { self.file.seek(to) }
}

#[test]
fn many_small_sources() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("transfer-many-{}", std::process::id()));
    std::fs::write(&path, [7]).unwrap();
    let count = || HANDLES.with(|handles| Arc::strong_count(handles) - 1);
    let window = Arc::<Mutex<ReadWindow>>::default();
    let mut files = (0..4096).map(|id| open(&path, id, window.clone()).unwrap()).collect::<Vec<_>>();
    let prepared = count();
    let mut peak = prepared;
    for (index, file) in files.iter_mut().enumerate() {
        if index % 10 == 0 { continue; }
        let mut buf = [0];
        assert_eq!(file.source.read_at(0, &mut buf), 1);
        assert_eq!(buf, [7]);
        peak = peak.max(count());
        window.lock().unwrap().finish(index);
        assert_eq!(count(), 0);
    }
    drop((files, window));
    assert_eq!(count(), 0);
    std::fs::remove_file(path).unwrap();
    eprintln!("transfer_files=4096 prepared_handles={prepared} active_handles={peak}");
    assert_eq!((prepared, peak), (0, 1));
}

#[test]
fn replaced_source_with_matching_size_and_time_is_rejected() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("transfer-replaced-{}", std::process::id()));
    let old = path.with_extension("old");
    std::fs::write(&path, [1, 2, 3]).unwrap();
    let modified = path.metadata().unwrap().modified().unwrap();
    let window = Arc::<Mutex<ReadWindow>>::default();
    let mut source = open(&path, 4, window.clone()).unwrap().source;
    std::fs::rename(&path, &old).unwrap();
    std::fs::write(&path, [4, 5, 6]).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    assert_eq!(source.read_at(0, &mut [0; 3]), 0);
    assert_eq!(window.lock().unwrap().take_error().unwrap().0, 4);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(old).unwrap();
}
