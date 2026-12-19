use super::*;

#[test]
fn literal_carry_is_bounded_and_matches_contiguous_search_at_every_width() {
    for query in ["a","aba","aa","aaaaaa","abaaaabab"] {
        let text = "aaaaabaabaabaaaaababaaaaaaaabaaaaabaaaab".repeat(4);
        for cols in 2..16 {
            let len = text.len() / cols * cols;
            let mut tail = Tail::default();
            let mut hits = Vec::new();
            for (row,data) in text.as_bytes()[..len].chunks_exact(cols).enumerate() {
                tail.row(row as i64,std::str::from_utf8(data).unwrap(),(row+1)*cols < len,query.len()-1,&|line,f| {
                    for (i,_) in line.match_indices(query) { f(i..i+query.len()); }
                }, |span| hits.push(span.start.0 as usize * cols + span.start.1));
                assert!(tail.suffix.len() < query.len()+8192);
            }
            assert!(tail.start.is_none());
            assert!(tail.suffix.is_empty());
            assert_eq!(hits,text[..len].match_indices(query).map(|(i,_)| i).collect::<Vec<_>>());
        }
    }
}

#[test]
fn round1_literal_limits_rescanned_bytes() {
    let mut tail = Tail::default();
    let seen = std::cell::Cell::new(0);
    for line in 0..16384 {
        tail.row(line,&"a".repeat(128),line != 16383,4095,&|s,_| seen.set(seen.get()+s.len()),|_| panic!());
    }
    assert_eq!(seen.get(),2*1024*1024 + 255*4095);
    assert!(tail.suffix.is_empty());
}

#[test]
fn round1_literal_preserves_offsets_across_batches_in_both_case_modes() {
    let mut text = "a".repeat(65536);
    let query = "Bc".repeat(2048);
    text.replace_range(8100..12196,&query);
    text.replace_range(23500..27596,&query.to_ascii_lowercase());
    for sensitive in [true,false] {
        let search = |s: &str| if sensitive { s.to_owned() } else { s.to_ascii_lowercase() };
        let pattern = search(&query);
        let mut tail = Tail::default();
        let mut starts = Vec::new();
        for (i,row) in text.as_bytes().as_chunks::<16>().0.iter().enumerate() {
            tail.row(i as i64,std::str::from_utf8(row).unwrap(),i != 4095,query.len()-1,&|s,f| {
                for (j,_) in search(s).match_indices(&pattern) { f(j..j+pattern.len()); }
            },|span| starts.push(span.start.0 as usize*16 + span.start.1));
        }
        assert_eq!(starts,search(&text).match_indices(&pattern).map(|(i,_)| i).collect::<Vec<_>>());
    }
}
