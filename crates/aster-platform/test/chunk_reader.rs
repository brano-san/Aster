use super::*;

#[test]
fn empty_partial_and_oversize_keep_order_and_release_buffers() {
    let mut cursor = Cursor::default();
    let mut out = Vec::new();
    let mut data = [Vec::new(), vec![1; 8]].into_iter();
    assert_eq!(cursor.read(&mut [0; 3], || data.next()), 3);
    assert_eq!(cursor.batch(&mut out, || panic!(), || panic!()), 5);
    assert_eq!(out, vec![1; 5]);
    assert_eq!(cursor.batch(&mut out, || Some(vec![2; 2]), || Some(vec![3; 65539])), 2);
    assert_eq!(cursor.batch(&mut out, || panic!(), || panic!()), 65536);
    assert_eq!(cursor.batch(&mut out, || panic!(), || panic!()), 3);
    assert_eq!(out, [3; 3]);
    assert_eq!(cursor.batch(&mut out, || None, || panic!()), 0);
    assert_eq!((cursor.bytes.capacity(), out.capacity()), (0, 0));
    assert_eq!(cursor.batch(&mut out, || Some(vec![7]), || Some(vec![7])), 64);
}

thread_local! {
    pub static GROWTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn queued_small_blocks_grow_once_per_batch() {
    let chunks = std::cell::RefCell::new(vec![vec![42u8; 512]; 131072]);
    let take = || chunks.borrow_mut().pop();
    let mut cursor = Cursor::default();
    let mut output = Vec::new();
    GROWTH.set(0);
    let start = std::time::Instant::now();
    for _ in 0..8192 {
        assert_eq!(cursor.batch(&mut output, take, take), 8192);
        assert_eq!(output.capacity(), 8192);
    }
    eprintln!("MEASURE queued=67108864 growth={} time={:?}", GROWTH.get(), start.elapsed());
    assert_eq!(GROWTH.get(), 8192);
    let single = vec![1;512];
    let ptr = single.as_ptr();
    let mut only = Some(single);
    assert_eq!(cursor.batch(&mut output, || only.take(), || None), 512);
    assert_eq!(output.as_ptr(), ptr);
}

#[test]
fn prefixed_cursor_preserves_partial_reads_and_resumes_batching() {
    let mut cursor = Cursor::with_prefix(vec![7; 65539]);
    let mut head = [0; 2];
    assert_eq!(cursor.read(&mut head, || panic!()), 2);
    assert_eq!(head, [7; 2]);
    let mut buffer = Vec::new();
    for size in [65536, 1] {
        assert_eq!(cursor.batch(&mut buffer, || panic!(), || panic!()), size);
        assert!(buffer.iter().all(|&b| b == 7));
    }
    assert_eq!(cursor.batch(&mut buffer, || Some(vec![8; 32]), || Some(vec![9; 32])), 2048);
    assert_eq!(&buffer[..32], &[8; 32]);
    assert!(buffer[32..].iter().all(|&b| b == 9));
}
