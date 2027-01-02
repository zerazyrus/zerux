//! Leaves the sounds of hesitation out of a transcript, with the punctuation they came with.

use std::sync::LazyLock;

use fancy_regex::{Captures, Regex as Looking, escape};
use regex::Regex;

const UNIVERSAL: [&str; 13] = ["uh", "uhm", "umm", "uhh", "uhhh", "ehh", "ehm", "ahm", "hmm", "hm", "mmm", "хм", "ммм"];

fn of_language(language: &str) -> &'static [&'static str] {
    match language {
        "en" => &["um", "ah", "eh"],
        "de" => &["äh", "ähm"],
        "fr" => &["euh"],
        "pl" => &["yyy", "yyyy", "eee", "eeee"],
        _ => &[],
    }
}

const WORD: &str = r"[\p{L}\p{M}\p{N}_]";
const COMMA: &str = ",，،、､";
const SPACE: &str = r"[^\S\r\n]";

static AFTER_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[\p{L}\p{M}\p{N}\p{Sc}\p{So}_%#][\p{Pe}\p{Pf}"'“‘«]*$"#).expect("a fixed pattern"));
/// A French quotation ends with a space and a mark.
static AFTER_QUOTED_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{M}\p{N}\p{Sc}\p{So}_%#]\s»$").expect("a fixed pattern"));
static AFTER_SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:^|[\r\n]|[\p{Sentence_Terminal}…][\p{Pe}\p{Pf}"'“‘«\s]*)$"#).expect("a fixed pattern"));
static OWN_ENDING: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[.。．｡।۔]$").expect("a fixed pattern"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\S\r\n]{2,}").expect("a fixed pattern"));
static AROUND_LINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\S\r\n]*([\r\n])[^\S\r\n]*").expect("a fixed pattern"));

/// Matches `cue`, a phrase to leave alone, whatever spaces it was written with.
pub fn cue_pattern(cue: &str) -> Option<String> {
    let words: Vec<_> = cue.split_whitespace().map(|word| escape(word).into_owned()).collect();
    (!words.is_empty()).then(|| words.join(r"\s+"))
}

fn pattern(language: &str, cue: Option<&str>) -> Option<Looking> {
    let words: Vec<_> = UNIVERSAL.iter().chain(of_language(language)).copied().collect();
    let cue = format!("(?:{})(?!{WORD})", cue_pattern(cue.unwrap_or_default()).as_deref().unwrap_or("(?!)"));
    // A filler inside hmm.ai, hmm@example.com, x-uh or src/hmm is part of that name.
    let word = format!("(?!{cue})(?:{})", words.join("|"));
    // A stuttered um-um goes as one filler, while uh-uh means no.
    let filler = format!(r"(?!uh-uh(?!{WORD})){word}(?:-{word})*(?![-.@/\\]?{WORD})");
    let not_cue = format!("(?!(?<!{WORD}){cue})");
    let comma = format!("{not_cue}[{COMMA}]");
    // An ASCII mark glued to what follows starts the next token: !important, :root, !=, :).
    let next_token = format!(r#"(?![!?:;]+\.*[^\s{COMMA}\p{{Terminal_Punctuation}}\p{{Pe}}\p{{Pf}}"'“‘«…\u{{2013}}\u{{2014}}]|[:;]\))"#);
    // One full stop, or several marks such as "?!" and "...". French puts a space before "?".
    let ending = format!(r"(?:{SPACE}+(?!\.))?(?:{not_cue}{next_token}(?![{COMMA}])[\p{{Terminal_Punctuation}}…])+");
    let before = format!(r"(?<!{WORD})(?<!{WORD}-)(?<![@/\\])");
    Looking::new(&format!(
        r"(?i)(?<!{WORD})({cue})|(?<!{SPACE})((?:{SPACE}*{comma}){{0,3}}{SPACE}*){before}{filler}(?:(?:{comma}|{SPACE})+{filler})*(?:{comma})?({ending}|\s*\z)?"
    ))
    .ok()
}

fn kept(text: &str, found: &Captures<str>) -> String {
    let part = |index: usize| found.get(index).map(|part| part.as_str());
    if let Some(cue) = part(1) {
        return cue.to_owned();
    }
    let whole = found.get(0).expect("the whole match");
    let (separator, ending) = (part(2).unwrap_or_default(), part(3).unwrap_or_default());
    let (before, after) = (&text[..whole.start()], &text[whole.start()..]);
    if ending.is_empty() && whole.end() < text.len() {
        return separator.to_owned();
    }
    let after_word = AFTER_WORD.is_match(before) || (AFTER_QUOTED_WORD.is_match(before) && after.starts_with(|next: char| next == ',' || next.is_whitespace()));
    // The period before a comma ends an abbreviation (etc., uh?), not the sentence.
    let after_comma = !separator.trim().is_empty();
    let owns_ending = if !after_comma && AFTER_SENTENCE.is_match(before) { !ending.contains('…') && !ending.contains("..") } else { OWN_ENDING.is_match(ending) };
    if !after_word && owns_ending {
        String::new()
    } else if after_word || after_comma {
        ending.to_owned()
    } else {
        format!("{separator}{ending}")
    }
}

/// `text` in `language` without its filler words, except `cue`, the word that marks a correction.
pub fn remove(text: &str, language: Option<&str>, cue: Option<&str>) -> String {
    let language = language.and_then(|language| language.split(['-', '_']).next()).unwrap_or_default().to_lowercase();
    let filtered = match pattern(&language, cue) {
        Some(pattern) => pattern.replace_all(text, |found: &Captures<str>| kept(text, found)).into_owned(),
        None => text.to_owned(),
    };
    AROUND_LINES.replace_all(&SPACES.replace_all(&filtered, " "), "$1").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::remove;

    #[test]
    fn fillers_go_with_their_punctuation() {
        for (text, clean) in [
            ("Um, open the, uh, settings.", "open the, settings."),
            ("Open it, um.", "Open it."),
            ("Hmm. Is that right, uh?", "Is that right?"),
            ("Wait, um-um, what?", "Wait, what?"),
            ("uh-uh, not that", "uh-uh, not that"),
            ("Go to hmm.ai or src/uh and x-uh", "Go to hmm.ai or src/uh and x-uh"),
            ("The umbrella is um open", "The umbrella is open"),
            ("uh", ""),
            ("one\n um two", "one\ntwo"),
            ("Well uh... maybe", "Well... maybe"),
        ] {
            assert_eq!(remove(text, Some("en"), None), clean, "{text}");
        }
    }

    #[test]
    fn other_languages_keep_their_words() {
        assert_eq!(remove("Ừm, um tùm quá, hmm, mở ra đi", Some("vi"), None), "Ừm, um tùm quá, mở ra đi");
        assert_eq!(remove("Äh, ich um acht", Some("de-DE"), None), "ich um acht");
        assert_eq!(remove("um hmm", None, None), "um");
        assert_eq!(remove("Il a dit « oui », euh ?", Some("fr"), None), "Il a dit « oui » ?");
    }

    #[test]
    fn the_word_for_corrections_stays() {
        assert_eq!(remove("Make it 42, um, 24, uh, now", Some("en"), Some("um")), "Make it 42, um, 24, now");
    }
}
