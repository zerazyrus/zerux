//! Where a query occurs in shown text, counted as the UI does to highlight it: ignoring case,
//! with straight quotes finding curly ones, composed and decomposed accents alike, and any run
//! of whitespace for a space.

use icu_normalizer::ComposingNormalizer;
use regex::Regex;

/// The text around a hit to start at, as a search result showed it.
pub struct Near {
    pub before: Vec<char>,
    pub after: Vec<char>,
}

pub struct Query {
    pattern: Option<Regex>,
    /// The query has no letter or digit.
    is_symbols: bool,
}

pub fn fold(text: &str) -> String {
    // "İ" lowercases to two characters, unlike any other.
    let lower = text.replace('İ', "i").to_lowercase();
    let straight: String = lower
        .chars()
        .map(|c| match c {
            'ς' => 'σ',
            '‘' | '’' => '\'',
            '“' | '”' => '"',
            other => other,
        })
        .collect();
    ComposingNormalizer::new_nfc().normalize(&straight).into_owned()
}

impl Query {
    pub fn new(query: &str) -> Query {
        let folded = fold(query);
        let words: Vec<String> = folded.split_whitespace().map(regex::escape).collect();
        let pattern = if words.is_empty() { None } else { Regex::new(&words.join(r"\s+")).ok() };
        Query { pattern, is_symbols: !folded.contains(char::is_alphanumeric) }
    }

    pub fn count(&self, text: &str) -> u64 {
        self.pattern.as_ref().map_or(0, |pattern| pattern.find_iter(&fold(text)).count() as u64)
    }

    /// The hit in `segments` that reads most like `near`: the one sharing the most letters and
    /// digits on both sides. A hit never spans two segments. Shown text differs from its source in marks and spacing.
    pub fn nearest(&self, segments: &[String], near: &Near) -> u64 {
        let Some(pattern) = &self.pattern else { return 0 };
        let whole = segments.iter().map(|text| fold(text)).collect::<Vec<_>>().join("\u{1}");
        let (mut best, mut most, mut last_end) = (0, 0, 0);
        for (index, hit) in pattern.find_iter(&whole).enumerate() {
            // Symbols with nothing between them all see the same text around.
            let is_repeat = self.is_symbols && index > 0 && !whole[last_end..hit.start()].contains(char::is_alphanumeric);
            last_end = hit.end();
            if is_repeat {
                continue;
            }
            let shared = shared(near.before.iter().rev(), whole[..hit.start()].chars().rev()) + shared(near.after.iter(), whole[hit.end()..].chars());
            if shared > most {
                (best, most) = (index as u64, shared);
            }
        }
        best
    }
}

fn shared<'a>(near: impl Iterator<Item = &'a char>, text: impl Iterator<Item = char>) -> usize {
    let near = near.copied().filter(|c| c.is_alphanumeric());
    near.zip(text.filter(|c| c.is_alphanumeric())).take_while(|(a, b)| a == b).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_as_the_ui_highlights() {
        let count = |query: &str, text: &str| Query::new(query).count(text);
        assert_eq!(count("fix it", "Fix  it, then FIX\nit"), 2);
        assert_eq!(count("don't", "I don’t"), 1);
        assert_eq!(count("việt", "VIE\u{302}\u{323}T Việt viet"), 2);
        assert_eq!(count("aa", "aaaa"), 2);
        assert_eq!(count("a.b(", "a.b( axb("), 1);
        assert_eq!(count("e", "e\u{301}"), 0);
    }

    #[test]
    fn a_search_result_leads_to_its_own_hit() {
        let segments = ["the cat sat".to_owned(), "a cat ran off".to_owned()];
        let near = |before: &str, after: &str| Near { before: before.chars().collect(), after: after.chars().collect() };
        assert_eq!(Query::new("cat").nearest(&segments, &near("**a** ", " ran")), 1);
        assert_eq!(Query::new("cat").nearest(&segments, &near("nothing", "alike")), 0);
    }
}
