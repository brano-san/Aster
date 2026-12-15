use super::*;

#[test]
fn dense_coordinates_expire_without_moving_survivors_and_fall_back_losslessly() {
    let mut hits = History::default();
    for row in -1000..0 {
        hits.push(Span { start: (row,1), end: (row,79) },80);
    }
    assert_eq!(std::mem::size_of_val(&hits.blocks[0].cells[0]), 8);
    assert_eq!(std::mem::size_of::<Span>(), 32);
    let next = &hits.blocks[0].cells[1] as *const _;
    hits.trim((-999,0),(-2,79));
    assert_eq!(hits.len(),998);
    assert_eq!(&hits.blocks[0].cells[0] as *const _,next);
    let far = Span { start: (u32::MAX as i64,0), end: (u32::MAX as i64+1,2) };
    hits.push(far,80);
    assert_eq!(hits.get(998),Some(far));
    assert_eq!(hits.get(0).unwrap().start,(-999,1));
    hits.trim(far.start,far.end);
    assert_eq!(Group::History(&hits).iter_from(0).collect::<Vec<_>>(),[far]);
    hits.clear();
    hits.push(Span { start: (0,0),end: (1,1) },2);
    assert_eq!(hits.get(0).unwrap().end,(1,1));
}

#[test]
fn round1_history_rebases_at_the_live_window() {
    for width in [4096,80] {
        let span = |y| Span {start:(y,0),end:(y,0)};
        let edge = (u32::MAX as usize / width) as i64;
        let mut h = History::default();
        h.push(span(0),width);
        h.push(span(edge),width);
        h.trim((edge,0),(edge,0));
        h.push(span(edge+1),width);
        assert_eq!(h.get(0),Some(span(edge)));
        assert_eq!(h.get(1),Some(span(edge+1)));
        assert_eq!(h.blocks[0].cells.len(),2);
        assert!(h.blocks[0].wide.is_empty());
    }
}

#[test]
fn round1_history_clear_releases_the_compact_and_wide_arrays() {
    for explicit in [true,false] {
        let mut t = crate::Terminal::new(crate::Size::new(80,2),crate::Options {scrollback:4096,..Default::default()},std::sync::Arc::new(|_| {}));
        t.feed(&vec![b'a';80*4098]);
        t.set_search("a",Default::default()).unwrap();
        assert_eq!(t.search_status().unwrap().count,4098*80);
        if explicit { t.clear_history(); } else { t.feed(b"\x1b[3J"); }
        assert_eq!(t.search_status().unwrap().count,160);
        let h = &t.search.as_ref().unwrap().history;
        assert_eq!(h.blocks.capacity(),0);
    }
}

#[test]
fn round1_history_chunks_preserve_order_and_prune_both_ends() {
    let mut h = History::default();
    let span = |y| Span {start:(y,1),end:(y,3)};
    for start in [10,20,0] {
        let mut batch = History::default();
        for row in start..start+10 { batch.push(span(row),80); }
        if start == 0 { h.prepend(batch); } else { h.append(batch); }
    }
    for (first,last) in [(2,25),(11,24),(12,17)] {
        h.trim((first,0),(last,79));
        assert_eq!(Group::History(&h).iter_from(0).collect::<Vec<_>>(),(first..=last).map(span).collect::<Vec<_>>());
    }
    h.clear();
    assert_eq!(h.blocks.capacity(),0);
}

#[test]
fn arithmetic_runs_trim_both_ends_and_split_on_stride_or_width_overflow() {
    let point = |n:usize| ((n/80) as i64,n%80);
    let mut h = History::default();
    let mut expected = Vec::new();
    for i in (0..100_000).step_by(2).chain(100_000..101_000) {
        let span = Span { start:point(i),end:point(i) };
        expected.push(span);
        h.push(span,80);
    }
    assert_eq!(h.blocks.len(),2);
    assert!(h.blocks.iter().all(|b| b.cells.capacity() <= 16));
    let far = Span { start:(i64::from(u32::MAX),0),end:(i64::from(u32::MAX),2) };
    h.push(far,80);
    assert_eq!(h.get(expected.len()),Some(far));
    h.trim(point(199),point(100_035));
    assert_eq!(Group::History(&h).iter_from(0).collect::<Vec<_>>(),expected[100..50_036]);
    h.trim(point(400),point(420));
    assert_eq!(h.len(),11);
    assert_eq!(h.get(10).unwrap().start,point(420));
}

#[test]
fn short_regular_runs_do_not_allocate_one_deque_per_row() {
    for n in [15,16,17,32] {
        let mut h = History::default();
        for row in 0..25000 {
            for x in 0..n { h.push(Span { start:(row,x),end:(row,x) },80); }
        }
        assert_eq!(h.blocks.len(),(25000*n).div_ceil(MAX_PAIRS),"{n}");
        let capacity = h.blocks.iter().map(|b| b.cells.capacity()).sum::<usize>();
        assert!(capacity <= h.len()+MAX_PAIRS/2);
        for i in [MAX_PAIRS-1,MAX_PAIRS,MAX_PAIRS+1] {
            let span = Group::History(&h).iter_from(i).next().unwrap();
            assert_eq!(span.start,((i/n) as i64,i%n));
        }
        assert_eq!(h.len(),25000*n);
        h.trim((20,1),(24997,2));
        let g = Group::History(&h);
        assert_eq!(g.iter_from(1).next().unwrap().start,(20,2));
        assert_eq!(g.iter_from(1).next_back().unwrap().end,(24997,2));
    }
}

#[test]
fn irregular_prefix_still_packs_the_dense_suffix() {
    let mut h = History::default();
    for x in (0..2_000_000).filter(|x| *x!=1 && *x!=150000) {
        let p = ((x/80) as i64,x%80);
        h.push(Span { start:p,end:p },80);
    }
    assert!(h.blocks.iter().map(|b| b.cells.capacity()).sum::<usize>()<=128);
    h.trim((1,1),(24999,34));
    let g = Group::History(&h);
    assert_eq!(g.iter_from(0).count(),h.len());
    assert_eq!(g.iter_from(0).next_back().unwrap().end,(24999,34));
    for (i,s) in g.iter_from(149900).enumerate() { assert_eq!(h.get(i+149900),Some(s)); }
}
