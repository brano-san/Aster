use super::*;

#[test]
fn dense_coordinates_expire_without_moving_survivors_and_fall_back_losslessly() {
    let mut hits = History::default();
    for row in -1000..0 {
        hits.push(Span { start: (row,1), end: (row,79) },80);
    }
    assert_eq!(std::mem::size_of_val(&hits.cells[0]), 8);
    assert_eq!(std::mem::size_of::<Span>(), 32);
    let next = &hits.cells[1] as *const _;
    hits.trim((-999,0),(-2,79));
    assert_eq!(hits.len(),998);
    assert_eq!(&hits.cells[0] as *const _,next);
    let far = Span { start: (u32::MAX as i64,0), end: (u32::MAX as i64+1,2) };
    hits.push(far,80);
    assert_eq!(hits.get(998),Some(far));
    assert_eq!(hits.get(0).unwrap().start,(-999,1));
    hits.trim(far.start,far.end);
    assert_eq!(hits.iter().collect::<Vec<_>>(),[far]);
    hits.clear();
    hits.push(Span { start: (0,0),end: (1,1) },2);
    assert_eq!(hits.get(0).unwrap().end,(1,1));
}
