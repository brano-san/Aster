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
