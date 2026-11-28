use std::ops::Range;

use ropey::Rope;

/// All matches of `query` in `rope`, as char ranges, without overlaps, from start to end.
///
/// When `case_sensitive` is false, a char matches when its lowercase form matches.
/// A char whose lowercase form has more than one char (for example `İ`) only matches itself.
pub fn find_all(rope: &Rope, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    let fold = |c: char| {
        if case_sensitive {
            return c;
        }
        let mut lower = c.to_lowercase();
        match (lower.next(), lower.next()) {
            (Some(l), None) => l,
            _ => c,
        }
    };
    let needle: Vec<char> = query.chars().map(fold).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let haystack: Vec<char> = rope.chars().map(fold).collect();
    let mut matches = Vec::new();
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if haystack[i..i + needle.len()] == needle[..] {
            matches.push(i..i + needle.len());
            i += needle.len();
        } else {
            i += 1;
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_all_matches_as_char_ranges() {
        let rope = Rope::from_str("é cat Cat CAT");
        assert_eq!(find_all(&rope, "cat", true), vec![2..5]);
        assert_eq!(find_all(&rope, "cat", false), vec![2..5, 6..9, 10..13]);
    }

    #[test]
    fn matches_do_not_overlap() {
        assert_eq!(
            find_all(&Rope::from_str("aaaa"), "aa", true),
            vec![0..2, 2..4]
        );
    }

    #[test]
    fn empty_query_finds_nothing() {
        assert!(find_all(&Rope::from_str("abc"), "", false).is_empty());
    }
}
