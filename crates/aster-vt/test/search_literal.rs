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
                assert!(tail.suffix.len() < query.len());
            }
            assert!(tail.start.is_none());
            assert!(tail.suffix.is_empty());
            assert_eq!(hits,text[..len].match_indices(query).map(|(i,_)| i).collect::<Vec<_>>());
        }
    }
}
