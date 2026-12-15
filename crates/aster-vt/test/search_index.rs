use super::*;
use std::sync::Arc;

#[test]
fn visible_matches_arrive_first_and_final_rows_equal_synchronous_search() {
    let mut term = Terminal::new(Size::new(8, 4), Default::default(), Arc::new(|_| {}));
    for _ in 0..127 { term.feed(b"hit\r\n"); }
    term.feed(b"1234567hit\r\n");
    for _ in 0..20 { term.feed(b"hit\r\n"); }
    let options = SearchOptions::default();
    term.set_search("hit", options).unwrap();
    let expected = term.search_overview().unwrap().rows;
    term.clear_search();
    let term = FairMutex::new(term);
    let mut notices = Vec::new();
    run(&term, "hit", options, &AtomicBool::new(false), |update| {
        notices.push(update);
        if update == Update::Visible {
            let count = term.lock().search_status().unwrap().count;
            assert!((1..=4).contains(&count));
        }
    });
    assert_eq!(notices.first(), Some(&Update::Visible));
    assert_eq!(notices.last(), Some(&Update::Complete));
    assert_eq!(term.lock().search_overview().unwrap().rows, expected);
}

#[test]
fn command_search_clips_shared_rows_and_stays_scoped_after_output() {
    let mut term = Terminal::new(Size::new(40, 4), Default::default(), Arc::new(|_| {}));
    term.feed(b"\x1b]133;B\x07hit \x1b]133;C\x07hit hit\x1b]133;D;0\x07 hit");
    let id = term.marked_command_id(None).unwrap();
    let term = FairMutex::new(term);
    run_scoped(&term, "hit", Default::default(), &AtomicBool::new(false), Some(id), |_| {});
    assert_eq!(term.lock().search_status().unwrap().count, 2);
    term.lock().feed(b"\r\nhit");
    assert_eq!(term.lock().search_status().unwrap().count, 2);
}

#[test]
fn appended_lines_keep_preview_hits_and_complete_the_index() {
    let term = FairMutex::new(Terminal::new(Size::new(12, 3), Default::default(), Arc::new(|_| {})));
    term.lock().feed(b"key before\r\n");
    let mut notices = Vec::new();
    run(&term, "key", Default::default(), &AtomicBool::new(false), |update| {
        notices.push(update);
        if update == Update::Visible {
            for _ in 0..4 { term.lock().feed(b"key new\r\n"); }
            assert_eq!(term.lock().search_status().unwrap().count, 1);
        }
    });
    assert_eq!(notices.last(), Some(&Update::Complete));
    assert_eq!(term.lock().search_status().unwrap().count, 5);
}

#[test]
fn extending_a_literal_revisits_only_candidate_rows_until_output_changes() {
    let mut term = Terminal::new(Size::new(16, 5), Default::default(), Arc::new(|_| {}));
    for _ in 0..200 { term.feed(b"skip\r\n"); }
    term.feed(b"find!\r\nfind");
    let term = FairMutex::new(term);
    let search = |query: &str| {
        let visits = std::cell::Cell::new(0);
        term.lock().restart_search();
        run_with_lines(&term, query, Default::default(), &AtomicBool::new(false), None, Some(&|s, hit| {
            visits.set(visits.get() + 1);
            for (i, _) in s.match_indices(query) { hit(i..i + query.len()); }
        }), |_| {});
        (visits.get(), term.lock().search_status().unwrap().count)
    };
    assert_eq!(search("find"), (202, 2));
    assert_eq!(search("find!"), (2, 1));
    term.lock().feed(b"!!");
    assert_eq!(search("find!!"), (202, 1));
    term.lock().feed(b"\r\n12345678901234find!!");
    assert_eq!(search("find!!").1, 2);
}

#[test]
fn older_scan_cannot_finish_a_newer_query_after_visible_callback() {
    let terminal = FairMutex::new(Terminal::new(Size::new(16, 3), Default::default(), Arc::new(|_| {})));
    terminal.lock().feed(b"alpha beta beta");
    let mut updates = Vec::new();
    run(&terminal, "alpha", Default::default(), &AtomicBool::new(false), |event| {
        updates.push(event);
        if event == Update::Visible {
            let pause = AtomicBool::new(false);
            run(&terminal, "beta", Default::default(), &pause, |event| {
                if event == Update::Visible { pause.store(true, Ordering::Release); }
            });
        }
    });
    assert_eq!(updates.last(), Some(&Update::Changed));
    assert_eq!(terminal.lock().search_status().unwrap().count, 2);
}

#[test]
fn mixed_suffix_reuses_only_complete_immutable_batches() {
    let mut t = Terminal::new(Size::new(16, 3), Default::default(), Arc::new(|_| {}));
    t.feed(&b"hit\r\n".repeat(256));
    t.feed("界hit\r\n12345678901234hit".as_bytes());
    let term = FairMutex::new(t);
    let matcher = |line: &str, hit: &mut dyn FnMut(std::ops::Range<usize>)| {
        for (i, _) in line.match_indices("hit") { hit(i..i+3); }
    };
    COPIED_ROWS.with(|n| n.set(0));
    let mut complete = false;
    run_with_lines(&term, "hit", Default::default(), &AtomicBool::new(false), None, Some(&matcher), |u| complete = u == Update::Complete);
    let mut t = term.lock();
    assert!(complete);
    assert_eq!(t.search_status().unwrap().count, 258);
    assert_eq!(COPIED_ROWS.with(|n| n.get()),4);
    assert!(t.search_candidates.is_none());
    assert_eq!(t.search_overview().unwrap().rows, (0..259).collect::<Vec<_>>());
}

#[test]
fn long_literal_tail_crosses_batches_without_copying_the_whole_grid() {
    let mut t = Terminal::new(Size::new(64,3), crate::Options { scrollback: 2048, ..Default::default() }, Arc::new(|_| {}));
    t.feed(&[b'a';8191]);
    t.feed(b"xyz");
    t.feed(&[b'a';65536]);
    t.feed(b"xy\r\nz");
    let term = FairMutex::new(t);
    let matcher = |line: &str, hit: &mut dyn FnMut(std::ops::Range<usize>)| {
        for (i, _) in line.match_indices("xyz") { hit(i..i+3); }
    };
    COPIED_ROWS.with(|n| n.set(0));
    run_with_lines(&term, "xyz", Default::default(), &AtomicBool::new(false), None, Some(&matcher), |_| {});
    assert_eq!(term.lock().search_status().unwrap().count,1);
    assert!(COPIED_ROWS.with(|n| n.get()) <= 3);
}

#[test]
fn wrapped_literal_rolls_back_partial_ascii_hits_on_unicode_and_stops_when_cancelled() {
    let mut t = Terminal::new(Size::new(64,3), crate::Options { scrollback: 600, ..Default::default() }, Arc::new(|_| {}));
    t.feed(&b"hit ".repeat(3000));
    t.feed("界hit".as_bytes());
    let term = FairMutex::new(t);
    let matcher = |line: &str, hit: &mut dyn FnMut(std::ops::Range<usize>)| {
        for (i, _) in line.match_indices("hit") { hit(i..i+3); }
    };
    run_with_lines(&term, "hit", Default::default(), &AtomicBool::new(false), None, Some(&matcher), |_| {});
    assert_eq!(term.lock().search_status().unwrap().count,3001);
    term.lock().feed(&[b'a';8192]);
    let cancelled = AtomicBool::new(false);
    let calls = std::cell::Cell::new(0);
    run_with_lines(&term,"absent", Default::default(), &cancelled,None,Some(&|_,_| {
        calls.set(calls.get()+1);
        cancelled.store(true,Ordering::Release);
    }), |u| assert_ne!(u,Update::Complete));
    assert!((1..=128).contains(&calls.get()));
}

#[test]
fn round1_scanner_origin_is_atomic_with_the_output_version() {
    let mut t = Terminal::new(Size::new(4,2),crate::Options {scrollback:2,..Default::default()},Arc::new(|_| {}));
    t.feed(b"AAAABBBBCCCCDDDD");
    let term = Arc::new(FairMutex::new(t));
    let writer = term.clone();
    AFTER_ORIGIN.set(Some(Box::new(move || writer.lock().feed(b"E"))));
    run_with_lines(&term,"B",Default::default(),&AtomicBool::new(false),None,Some(&|line,hit| {
        for (i,_) in line.match_indices('B') { hit(i..i+1); }
    }), |_| {});
    let mut t = term.lock();
    assert_eq!(t.search_status().unwrap().count,4);
    let mut points = (0..4).map(|_| t.search.as_mut().unwrap().step(true).unwrap()).collect::<Vec<_>>();
    points.sort();
    assert_eq!(points,(0..4).map(|x| Point::new(Line(-2),Column(x))).collect::<Vec<_>>());
}

#[test]
fn round1_scanner_keeps_wrapped_literal_bounded_during_output() {
    for preview in [true,false] {
        let mut t = Terminal::new(Size::new(128,24),crate::Options {scrollback:20000,..Default::default()},Arc::new(|_| {}));
        t.feed(&vec![b'a';2*1024*1024]);
        let term = FairMutex::new(t);
        let once = std::cell::Cell::new(false);
        let write = || { if !once.replace(true) { term.lock().feed(b"X"); } };
        COPIED_ROWS.with(|n| n.set(0));
        run_with_lines(&term,"X",Default::default(),&AtomicBool::new(false),None,Some(&|line,hit| {
            if !preview { write(); }
            for (i,_) in line.match_indices('X') { hit(i..i+1); }
        }), |u| if u == Update::Visible && preview { write(); });
        let copied = COPIED_ROWS.with(|n| n.get());
        assert_eq!(term.lock().search_status().unwrap().count,1);
        assert!(copied <= 24,"{copied}");
    }
}

#[test]
fn round1_scope_starts_matching_at_the_first_command_column() {
    for history in [false,true] {
        let mut t = Terminal::new(Size::new(8,2),Default::default(),Arc::new(|_| {}));
        t.feed(b"a\x1b]133;C\x07aa\x1b]133;D;0\x07");
        let id = t.marked_command_id(None).unwrap();
        if history { t.feed(b"\r\nb\r\nc"); }
        let term = FairMutex::new(t);
        run_scoped(&term,"aa",Default::default(),&AtomicBool::new(false),Some(id),|update| {
            if update == Update::Visible && !history {
                let t = term.lock();
                let hits = &t.search.as_ref().unwrap().preview;
                assert_eq!(hits.len(),1);
                assert_eq!((hits[0].start,hits[0].end),((0,1),(0,2)));
            }
        });
        assert_eq!(term.lock().search_status().unwrap().count,1);
        term.lock().feed(b"\r\naa");
        assert_eq!(term.lock().search_status().unwrap().count,1);
    }
}

#[test]
fn round1_history_publication_transfers_packed_matches() {
    let mut t = Terminal::new(Size::new(80,24),crate::Options {scrollback:3000,..Default::default()},Arc::new(|_| {}));
    t.feed(&vec![b'a';192000]);
    let term = FairMutex::new(t);
    UNDER_LOCK.set(0);
    run(&term,"a",SearchOptions {regex:true,..Default::default()},&AtomicBool::new(false),|_| {});
    assert_eq!(term.lock().search_status().unwrap().count,192000);
    assert_eq!(UNDER_LOCK.get(),0);
}

#[test]
fn total_long_wrapped_index_limits_row_clones_and_preserves_cross_boundary_matches() {
    let mut t = Terminal::new(Size::new(80,4),Default::default(),Arc::new(|_| {}));
    t.feed("a".repeat(8079).as_bytes());
    t.feed("界hit".as_bytes());
    t.feed("x".repeat(80000).as_bytes());
    t.feed(b"end");
    let term = FairMutex::new(t);
    for (query,regex) in [("界hit",false),("界h.t",true),("界.*end",true)] {
        let options = SearchOptions { regex,..Default::default() };
        let expected = {
            let mut t = term.lock();
            t.set_search(query,options).unwrap();
            assert_eq!(t.search_status().unwrap().count,1);
            t.search_overview().unwrap().rows
        };
        let matcher = |s:&str,hit:&mut dyn FnMut(std::ops::Range<usize>)| {
            if let (Some(a),Some(b)) = (s.find('界'),s.find("end")) { hit(a..b+3); }
        };
        PEAK_ROWS.set(0);
        let lines = (query == "界.*end").then_some(&matcher as &LineMatcher);
        run_with_lines(&term,query,options,&AtomicBool::new(false),None,lines,|_| {});
        assert_eq!(term.lock().search_overview().unwrap().rows,expected,"{query}");
        assert!(PEAK_ROWS.get()<=104,"{query} {}",PEAK_ROWS.get());
    }
}

#[test]
fn refinement_keeps_a_dense_prefix_without_per_row_coordinates() {
    let mut t = Terminal::new(Size::new(16,3),Default::default(),Arc::new(|_| {}));
    t.feed(&b"worker\r\n".repeat(1000));
    t.feed(b"skip\r\nworker");
    let term = FairMutex::new(t);
    for q in ["work","worker"] {
        let matcher = |s:&str,hit:&mut dyn FnMut(std::ops::Range<usize>)| {
            for (i,_) in s.match_indices(q) { hit(i..i+q.len()); }
        };
        run_with_lines(&term,q,Default::default(),&AtomicBool::new(false),None,Some(&matcher),|_| {});
        let mut t = term.lock();
        assert_eq!(t.search_status().unwrap().count,1001);
        let c = t.search_candidates.as_ref().unwrap();
        assert_eq!(c.prefix.end-c.prefix.start,1000);
        assert_eq!(c.rows.len(),1);
        t.restart_search();
    }
    term.lock().feed(b"x");
    assert!(term.lock().search_candidates.is_none());
}

#[test]
fn isolated_wide_row_does_not_force_grid_copies_for_the_remaining_history() {
    let mut t = Terminal::new(Size::new(48,4),Default::default(),Arc::new(|_| {}));
    t.feed("界hit\r\n".as_bytes());
    t.feed(&b"hit\r\n".repeat(1024));
    let term = FairMutex::new(t);
    let matcher = |s:&str,hit:&mut dyn FnMut(std::ops::Range<usize>)| {
        for (i,_) in s.match_indices("hit") { hit(i..i+3); }
    };
    COPIED_ROWS.set(0);
    run_with_lines(&term,"hit",Default::default(),&AtomicBool::new(false),None,Some(&matcher),|_| {});
    assert_eq!(term.lock().search_status().unwrap().count,1025);
    assert_eq!(COPIED_ROWS.get(),5);
    term.lock().scroll(crate::Scroll::Top);
    assert_eq!(term.lock().visible_matches()[0].start,2);
}

#[test]
fn wrapped_cancel_first_hit() {
    let mut t = Terminal::new(Size::new(80,24),crate::Options {scrollback:25_000,..Default::default()},Arc::new(|_| {}));
    t.feed(&vec![b'a';2_000_000]);
    let term = FairMutex::new(t);
    let cancel = AtomicBool::new(false);
    let calls = std::cell::Cell::new(0);
    let matcher = |line:&str,hit:&mut dyn FnMut(std::ops::Range<usize>) -> std::ops::ControlFlow<()>| {
        for (i,_) in line.match_indices('a') {
            calls.set(calls.get()+1);
            cancel.store(true,Ordering::Release);
            if hit(i..i+1).is_break() { break; }
        }
    };
    let mut updates = Vec::new();
    run_with_cancellable_lines(&term,"a{1}",SearchOptions {regex:true,..Default::default()},&cancel,None,LineSearch { matcher:&matcher,matches_empty:false },|u| updates.push(u));
    assert_eq!(calls.get(),1);
    assert_eq!(updates,[Update::Visible]);
}

#[test]
fn nullable_regex_keeps_wrapped_row_storage_bounded() {
    let mut t = Terminal::new(Size::new(80,24),crate::Options {scrollback:25_000,..Default::default()},Arc::new(|_| {}));
    t.feed(&vec![b'a';800_000]);
    let term = FairMutex::new(t);
    for query in ["a*","a+","z*"] {
        let options = SearchOptions {regex:true,..Default::default()};
        let expected = {
            let mut t = term.lock();
            t.set_search(query,options).unwrap();
            (t.search_status().unwrap().count,t.search_overview().unwrap().rows)
        };
        PEAK_ROWS.set(0);
        let mut notices = Vec::new();
        run(&term,query,options,&AtomicBool::new(false),|u| notices.push(u));
        assert_eq!(notices.first(),Some(&Update::Visible));
        assert_eq!(notices.last(),Some(&Update::Complete));
        let mut t = term.lock();
        assert_eq!((t.search_status().unwrap().count,t.search_overview().unwrap().rows),expected);
        assert!(PEAK_ROWS.get()<=204,"{query} {}",PEAK_ROWS.get());
    }
}

#[test]
fn repeated_match_joins_only_adjacent_wrapped_parts() {
    let mut t = Terminal::new(Size::new(80,4),Default::default(),Arc::new(|_| {}));
    for n in [8159,8160,8161,16320,20000] {
        t.feed(&vec![b'a';n]);
        t.feed("界Aa".as_bytes());
        t.feed(b"\r\n");
    }
    let term = FairMutex::new(t);
    for query in ["a*","a+","z*","_+"] {
        let options = SearchOptions {regex:true,..Default::default()};
        let mut t = term.lock();
        t.set_search(query,options).unwrap();
        let count = t.search_status().unwrap().count;
        let expected = t.search_overview().unwrap().rows;
        drop(t);
        run(&term,query,options,&AtomicBool::new(false),|_| {});
        let mut t = term.lock();
        assert_eq!(t.search_status().unwrap().count,count,"{query}");
        assert_eq!(t.search_overview().unwrap().rows,expected,"{query}");
    }
}

#[test]
fn empty_match_regex_peak_rows() {
    let mut t = Terminal::new(Size::new(80,24),crate::Options {scrollback:25_000,..Default::default()},Arc::new(|_| {}));
    t.feed(&vec![b'a';2_000_000]);
    let term = FairMutex::new(t);
    PEAK_ROWS.set(0);
    run(&term,"z*",SearchOptions {regex:true,..Default::default()},&AtomicBool::new(false),|_| {});
    assert_eq!(term.lock().search_status().unwrap().count,0);
    assert!(PEAK_ROWS.get()<=102);
}

#[test]
fn dense_candidates_after_a_header_or_a_gap_keep_ranges() {
    let mut t = Terminal::new(Size::new(16,3),crate::Options {scrollback:100_000,..Default::default()},Arc::new(|_| {}));
    t.feed(b"header\r\n");
    t.feed(&b"worker\r\n".repeat(45_000));
    t.feed(b"gap\r\n");
    t.feed(&"界worker\r\n".repeat(54_997).into_bytes());
    let term = FairMutex::new(t);
    for q in ["work","worker"] {
        let matcher = |s:&str,hit:&mut dyn FnMut(std::ops::Range<usize>)| {
            for (i,_) in s.match_indices(q) { hit(i..i+q.len()); }
        };
        run_with_lines(&term,q,Default::default(),&AtomicBool::new(false),None,Some(&matcher),|_| {});
        let mut t = term.lock();
        assert_eq!(t.search_status().unwrap().count,99_997);
        let c = t.search_candidates.as_ref().unwrap();
        assert!(c.rows.capacity() <= 8,"{}",c.rows.capacity());
        assert_eq!(c.prefix.end-c.prefix.start,45_000);
        assert_eq!(c.rows.len(),1);
        t.restart_search();
    }
}

#[test]
fn nullable_regex_bounds_total_workspace_through_both_entry_points() {
    use crate::search_wrapped::PEAK_MAP;
    let options = SearchOptions {regex:true,..Default::default()};
    let cancel = AtomicBool::new(false);
    for size in [800_000,2_000_000] {
        let mut t = Terminal::new(Size::new(80,24),crate::Options {scrollback:25_000,..Default::default()},Arc::new(|_| {}));
        t.feed(&vec![b'a';size]);
        let term = FairMutex::new(t);
        for query in ["a+","a*","z*","(?:a)*","(?:aa)*"] {
            let expected = {
                let mut t = term.lock();
                t.set_search(query,options).unwrap();
                (t.search_status().unwrap().count,t.search_overview().unwrap().rows)
            };
            for adapter in [true,false] {
                PEAK_ROWS.set(0);
                PEAK_MAP.set(0);
                let mut done = None;
                let update = |u| done = Some(u);
                if adapter {
                    let matcher = |line:&str,hit:&mut dyn FnMut(std::ops::Range<usize>) -> std::ops::ControlFlow<()>| {
                        if query != "z*" { let _ = hit(0..line.len()); }
                    };
                    let lines = LineSearch {matcher:&matcher,matches_empty:query.ends_with('*')};
                    run_standard_search(&term,query,options,&cancel,None,lines,update);
                } else {
                    run(&term,query,options,&cancel,update);
                }
                assert_eq!(done,Some(Update::Complete));
                assert_eq!(PEAK_MAP.get(),0,"{query} {size} {adapter}");
                assert!(PEAK_ROWS.get()<=103,"{query} {}",PEAK_ROWS.get());
                let mut t = term.lock();
                assert_eq!((t.search_status().unwrap().count,t.search_overview().unwrap().rows),expected,"{query} {size}");
            }
        }
    }
}

#[test]
fn standard_repeat_joins_offset_groups_but_preserves_custom_matchers() {
    let options = SearchOptions {regex:true,..Default::default()};
    let cancel = AtomicBool::new(false);
    let mut t = Terminal::new(Size::new(79,24),Default::default(),Arc::new(|_| {}));
    for n in 0..5 {
        t.feed(&vec![b'x';n]);
        t.feed(&b"abc".repeat(9000));
        t.feed(b"\r\n");
    }
    let term = FairMutex::new(t);
    for query in ["(?:abc)*","(?:abc)+","(?:ab)*","(?:bc)+"] {
        let expected = {
            let mut t = term.lock();
            t.set_search(query,options).unwrap();
            (t.search_status().unwrap().count,t.search_overview().unwrap().rows)
        };
        run(&term,query,options,&cancel,|_| {});
        let mut t = term.lock();
        assert_eq!((t.search_status().unwrap().count,t.search_overview().unwrap().rows),expected,"{query}");
    }
    assert!(!supports_chunked_repeat("ab*",options));
    assert!(!supports_chunked_repeat("(?:a|b)+",options));
    let calls = std::cell::Cell::new(0);
    let matcher = |_:&str,_:&mut dyn FnMut(std::ops::Range<usize>) -> std::ops::ControlFlow<()>| calls.set(calls.get()+1);
    let lines = || LineSearch {matcher:&matcher,matches_empty:false};
    run_with_cancellable_lines(&term,"a+",options,&cancel,None,lines(),|_| {});
    assert!(calls.get()>0);
    let mut updates = Vec::new();
    run_standard_search(&term,"a+",options,&cancel,None,lines(),|u| {
        updates.push(u);
        cancel.store(true,Ordering::Release);
    });
    assert_eq!(updates,[Update::Visible]);
}
