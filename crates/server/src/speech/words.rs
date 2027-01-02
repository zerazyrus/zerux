//! The user's dictionary: terms the recognizer should know, and what it writes instead of them.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use fancy_regex::Regex as Looking;
use icu_normalizer::ComposingNormalizerBorrowed;
use regex::Regex;
use serde::Deserialize;

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Word {
    pub term: String,
    pub aliases: Vec<String>,
}

// These scripts are written without spaces, so a neighbor in one of them still ends a word.
const UNSPACED: &str = r"\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}";
const MOST_LETTERS: usize = 50;

fn letter() -> String {
    format!(r"[[\p{{L}}\p{{M}}\p{{N}}]--[{UNSPACED}]]")
}

fn word_character() -> String {
    format!(r"[[\p{{L}}\p{{M}}\p{{N}}\p{{Pc}}]--[{UNSPACED}]]")
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"{0}(?:[^\s{UNSPACED}]*{0})?", letter())).expect("a fixed pattern"));
static WORD_CHARACTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{}$", word_character())).expect("a fixed pattern"));
static LETTERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}'’-]+$").expect("a fixed pattern"));
static NOT_LETTERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{M}\p{N}]+").expect("a fixed pattern"));
static POSSESSIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)['’]s$").expect("a fixed pattern"));
static INNER_POSSESSIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)['’]s\s").expect("a fixed pattern"));
static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\t\p{Zs}]+$").expect("a fixed pattern"));

/// A misheard term is at most this far from its spelling.
const CLOSE: f64 = 0.18;

fn simple(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn match_key(value: &str) -> String {
    if simple(value) {
        return value.to_ascii_lowercase();
    }
    NOT_LETTERS.replace_all(&ComposingNormalizerBorrowed::new_nfc().normalize(value), "").to_lowercase()
}

/// How an English word sounds. `value` is ASCII letters.
fn soundex(value: &str) -> [u8; 4] {
    let code = |letter: u8| match letter.to_ascii_uppercase() {
        b'B' | b'F' | b'P' | b'V' => b'1',
        b'C' | b'G' | b'J' | b'K' | b'Q' | b'S' | b'X' | b'Z' => b'2',
        b'D' | b'T' => b'3',
        b'L' => b'4',
        b'M' | b'N' => b'5',
        b'R' => b'6',
        _ => b'0',
    };
    let mut sound = [b'0'; 4];
    let Some((first, rest)) = value.as_bytes().split_first() else { return sound };
    sound[0] = first.to_ascii_uppercase();
    let (mut previous, mut at) = (code(*first), 1);
    for letter in rest {
        let next = code(*letter);
        if at < 4 && next != b'0' && next != previous {
            sound[at] = next;
            at += 1;
        }
        previous = next;
    }
    sound
}

fn edit_distance(left: &[u8], right: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (i, from) in left.iter().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, to) in right.iter().enumerate() {
            let replaced = diagonal + usize::from(from != to);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[right.len()]
}

fn preserve_case(original: &str, replacement: &str) -> String {
    let mut letters = original.chars().filter(|character| character.is_alphabetic());
    let capital = |character: char| character.to_uppercase().eq([character]);
    let Some(first) = letters.next() else { return replacement.to_owned() };
    if capital(first) && letters.all(capital) {
        return replacement.to_uppercase();
    }
    // A term with its own capitals (iOS, macOS) keeps its spelling.
    if capital(first) && replacement == replacement.to_lowercase() {
        let mut rest = replacement.chars();
        return rest.next().into_iter().flat_map(char::to_uppercase).chain(rest).collect();
    }
    replacement.to_owned()
}

struct Key {
    word: String,
    key: String,
    inner_possessives: usize,
    possessive: bool,
    /// How it sounds, if it is letters only.
    sound: Option<[u8; 4]>,
}

fn sound(key: &str) -> Option<[u8; 4]> {
    key.bytes().all(|byte| byte.is_ascii_alphabetic()).then(|| soundex(key))
}

fn keys(words: &[String]) -> Vec<Key> {
    let mut keys = Vec::new();
    for word in words {
        let mut known = HashSet::new();
        for source in [Some(word.clone()), word.contains('&').then(|| word.replace('&', " and "))].into_iter().flatten() {
            let key = match_key(&source);
            // A term that loses its symbols to one letter (C# -> c) would claim every such letter.
            let lost = key != source.split_whitespace().collect::<String>().to_lowercase();
            if (key.chars().count() < 2 && lost) || !simple(&key) || !known.insert(key.clone()) {
                continue;
            }
            keys.push(Key { word: word.clone(), inner_possessives: INNER_POSSESSIVE.find_iter(word).count(), possessive: POSSESSIVE.is_match(word), sound: sound(&key), key });
        }
    }
    keys
}

#[derive(Clone, Copy)]
struct Match<'a> {
    word: &'a str,
    score: f64,
    suffix: &'a str,
}

fn best_match<'a>(phrase: &'a str, keys: &'a [Key]) -> Option<Match<'a>> {
    let key = match_key(phrase);
    let suffix = POSSESSIVE.find(phrase).map_or("", |found| found.as_str());
    let stem = if suffix.is_empty() { key.as_str() } else { &key[..key.len() - 1] };
    if !simple(stem) || stem.len() > MOST_LETTERS {
        return None;
    }
    let inner = INNER_POSSESSIVE.find_iter(phrase).count();
    let mut best: Option<Match> = None;
    for custom in keys {
        if inner > custom.inner_possessives {
            continue;
        }
        let keeps = !suffix.is_empty() && !custom.possessive;
        let (candidate, suffix) = if keeps { (stem, suffix) } else { (key.as_str(), "") };
        if candidate == custom.key {
            return Some(Match { word: &custom.word, score: 0.0, suffix });
        }
        let (length, wanted) = (candidate.len(), custom.key.len());
        let longest = length.max(wanted) as f64;
        if length < 4 || wanted < 4 || length.abs_diff(wanted) as f64 > (longest * 0.25).max(2.0) {
            continue;
        }
        let distance = edit_distance(candidate.as_bytes(), custom.key.as_bytes()) as f64 / longest;
        let alike = custom.sound.is_some() && sound(candidate) == custom.sound;
        let score = if alike { distance * 0.3 } else { distance };
        if score < CLOSE && best.is_none_or(|best| score < best.score) {
            best = Some(Match { word: &custom.word, score, suffix });
        }
    }
    best
}

/// Writes misheard terms as the dictionary spells them, and aliases as their term.
pub struct Corrector {
    keys: Vec<Key>,
    /// Matches any spelling of the dictionary.
    spelled: Option<Looking>,
    terms: HashMap<String, String>,
}

fn fold(value: &str) -> String {
    value.replace('’', "'").to_lowercase()
}

fn normalize(word: &str) -> String {
    word.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Spelling {
    spelling: String,
    term: String,
}

fn spellings(words: &[Word]) -> (Vec<String>, Vec<Spelling>) {
    let mut seen: HashMap<String, String> = HashMap::new();
    let (mut terms, mut spellings) = (Vec::new(), Vec::new());
    for word in words.iter().take(100) {
        let named = normalize(&word.term);
        if named.is_empty() || named.chars().count() > MOST_LETTERS {
            continue;
        }
        // The first spelling wins. A later entry named like it lends its aliases to that term,
        // because cleanup corrects the text again and must not change it.
        let preferred = seen.get(&named.to_lowercase()).cloned().unwrap_or_else(|| named.clone());
        for spelling in std::iter::once(named).chain(word.aliases.iter().take(8).map(|alias| normalize(alias))) {
            let key = spelling.to_lowercase();
            if spelling.is_empty() || spelling.chars().count() > MOST_LETTERS || seen.contains_key(&key) {
                continue;
            }
            seen.insert(key, preferred.clone());
            if spelling == preferred {
                terms.push(preferred.clone());
            }
            spellings.push(Spelling { spelling, term: preferred.clone() });
        }
    }
    spellings.sort_by_key(|spelling| std::cmp::Reverse(spelling.spelling.chars().count()));
    (terms, spellings)
}

/// The dictionary's terms, each once.
pub fn terms(words: &[Word]) -> Vec<String> {
    spellings(words).0
}

/// What a recognizer is told to expect: hints first, so they survive the limit of 100.
pub fn vocabulary(hints: &[String], terms: &[String], accepts: impl Fn(&str) -> bool) -> Vec<String> {
    let mut seen = HashSet::new();
    hints.iter().chain(terms).filter(|word| seen.insert(word.as_str()) && accepts(word)).take(100).cloned().collect()
}

pub fn apply_aliases(text: &str, words: &[Word]) -> String {
    Corrector::new(&[], words).correct(text)
}

impl Corrector {
    /// `words` are also found when misheard; `dictionary` only as it is spelled.
    pub fn new(words: &[String], dictionary: &[Word]) -> Self {
        let (_, spellings) = spellings(dictionary);
        let branch = |spelling: &str| regex::escape(spelling).replace(['\'', '’'], "['’]").replace(' ', r"[\t\p{Zs}]+");
        let branches: Vec<String> = spellings.iter().map(|spelling| branch(&spelling.spelling)).collect();
        let edge = word_character();
        let spelled = (!branches.is_empty()).then(|| Looking::new(&format!("(?i)(?<!{edge})(?:{})(?!{edge})", branches.join("|"))).ok()).flatten();
        let mut terms = HashMap::new();
        for spelling in spellings {
            terms.entry(fold(&spelling.spelling)).or_insert(spelling.term);
        }
        Corrector { keys: keys(words), spelled, terms }
    }

    pub fn correct(&self, text: &str) -> String {
        let Some(spelled) = &self.spelled else { return self.correct_misheard(text) };
        let mut output = String::with_capacity(text.len());
        let mut cursor = 0;
        for found in spelled.find_iter(text).map_while(Result::ok) {
            output += &self.correct_misheard(&text[cursor..found.start()]);
            output += self.terms.get(&fold(&normalize(found.as_str()))).map_or(found.as_str(), String::as_str);
            cursor = found.end();
        }
        output + &self.correct_misheard(&text[cursor..])
    }

    fn correct_misheard(&self, text: &str) -> String {
        if self.keys.is_empty() {
            return text.to_owned();
        }
        // Punctuation around words stays; only spaces can join them to one term.
        let tokens: Vec<_> = TOKEN.find_iter(text).filter(|token| LETTERS.is_match(token.as_str())).map(|token| token.range()).collect();
        let in_word = |character: Option<char>| character.is_some_and(|character| WORD_CHARACTER.is_match(character.encode_utf8(&mut [0; 4])));
        let joined = |index: usize| SPACE.is_match(&text[tokens[index].end..tokens[index + 1].start]);
        let mut output = String::with_capacity(text.len());
        let (mut cursor, mut index) = (0, 0);
        while index < tokens.len() {
            let start = tokens[index].start;
            let mut most = 1;
            while most < 4 && index + most < tokens.len() && joined(index + most - 1) {
                most += 1;
            }
            let mut best: Option<(usize, Match)> = None;
            for count in (1..=most).rev() {
                let end = tokens[index + count - 1].end;
                if in_word(text[..start].chars().next_back()) || in_word(text[end..].chars().next()) {
                    continue;
                }
                let Some(found) = best_match(&text[start..end], &self.keys) else { continue };
                // The longest exact match wins; equally close ones go shorter, so they do not
                // swallow the next word.
                if best.is_none_or(|(_, best)| found.score <= best.score) {
                    best = Some((count, found));
                }
                if found.score == 0.0 {
                    break;
                }
            }
            let Some((count, found)) = best else {
                index += 1;
                continue;
            };
            let end = tokens[index + count - 1].end;
            output += &text[cursor..start];
            output += &preserve_case(&text[start..end - found.suffix.len()], found.word);
            output += found.suffix;
            cursor = end;
            index += count;
        }
        output + &text[cursor..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(terms: &[&str]) -> Vec<String> {
        terms.iter().map(|term| (*term).to_owned()).collect()
    }

    fn entry(term: &str, aliases: &[&str]) -> Word {
        Word { term: term.into(), aliases: words(aliases) }
    }

    #[test]
    fn misheard_terms_are_spelled_as_in_the_dictionary() {
        let correct = |terms: &[&str], text: &str| Corrector::new(&words(terms), &terms.iter().map(|term| entry(term, &[])).collect::<Vec<_>>()).correct(text);
        assert_eq!(correct(&["GitHub", "Kubernetes"], "git hub's kubernetis, GIT HUB"), "GitHub's Kubernetes, GITHUB");
        assert_eq!(correct(&["GitHub", "GitHub Actions"], "git hub actions"), "GitHub Actions");
        assert_eq!(correct(&["R2", "R2 Code"], "r 2 codex"), "R2 codex");
        assert_eq!(correct(&["PostgreSQL"], "postgres is fast"), "PostgreSQL is fast");
        assert_eq!(correct(&["C#"], "see section c"), "see section c");
        assert_eq!(correct(&["zerux"], "Zerus chạy tốt, mở zeruks"), "Zerux chạy tốt, mở zerux");
        assert_eq!(correct(&["Zerux"], "không có gì để sửa"), "không có gì để sửa");
    }

    #[test]
    fn aliases_become_their_term_as_whole_words() {
        let dictionary = [entry("worktree", &["guốc tri", "quốc tri"]), entry("Zerux", &["ze rút", "anh's"])];
        assert_eq!(apply_aliases("Mở Guốc  tri mới, ze rút. Ze rúta; ANH’S", &dictionary), "Mở worktree mới, Zerux. Ze rúta; Zerux");
        assert_eq!(apply_aliases("我用ze rút工作", &dictionary), "我用Zerux工作");
        assert_eq!(apply_aliases("x", &[]), "x");
    }

    #[test]
    fn the_first_of_two_equal_terms_wins() {
        let dictionary = [entry("GitHub", &[]), entry("github", &["gít hấp"])];
        assert_eq!(terms(&dictionary), ["GitHub"]);
        assert_eq!(apply_aliases("gít hấp", &dictionary), "GitHub");
        assert_eq!(vocabulary(&words(&["Zerux"]), &words(&["a", "Zerux", "<b>"]), |word| !word.contains('<')), ["Zerux", "a"]);
    }
}
