//! Picks names and jargon out of on-screen text.
//!
//! Misheard words get pulled towards these, so a name that sounds like
//! everyday English does more harm than good and is left out.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::ScreenNames;
use crate::english::{is_common, is_ordinary, looks_like_secret, sounds_common};
use crate::name_fix::{key, known_keys, word_keys};

/// How much text on each side of the cursor counts as context, in characters.
pub const CHARS_BEFORE: usize = 500;
pub const CHARS_AFTER: usize = 200;

const MAX_NAMES: usize = 50;
const MAX_NAME_CHARS: usize = 40;
const MAX_PHRASE_WORDS: usize = 3;

/// Text read from the screen when a dictation starts. It has no `Debug`, so
/// it can't end up in a log.
#[derive(Default)]
pub struct ScreenText {
    pub title: String,
    pub before_cursor: String,
    pub after_cursor: String,
}

static URL_OR_EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https?://\S+|www\.\S+|\S+@\S+\.\S+|[\w\-.]+\.\w{2,}/\S*").unwrap()
});
static RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}._\-/+=]+").unwrap());
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{L}[\p{L}\p{N}]*(?:[._\-]+[\p{L}\p{N}]+)*").unwrap());
static SENTENCE_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:[.!?:]['")\]]*\s+|\n\s*|^\s*)[\s\-*#>"'(\[`\d.]*$"#).unwrap()
});
static TITLE_SEPARATOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+[-|–—]\s+").unwrap());

pub fn screen_names(screen: &ScreenText, known_words: &[String]) -> ScreenNames {
    let known: HashSet<String> = known_words.iter().map(|word| key(word)).collect();
    let on_screen = [&screen.title, &screen.before_cursor, &screen.after_cursor]
        .into_iter()
        .flat_map(|text| word_keys(text))
        .chain(known_keys(known_words))
        .collect();
    ScreenNames {
        names: pick_names(screen, known),
        on_screen,
    }
}

/// The names and jargon in `screen`, best first: the window title, then what
/// is nearest to the cursor. `seen` holds the keys of what to leave out.
fn pick_names(screen: &ScreenText, mut seen: HashSet<String>) -> Vec<String> {
    let before = drop_cut_word(&screen.before_cursor, CHARS_BEFORE, false);
    let after = drop_cut_word(&screen.after_cursor, CHARS_AFTER, true);
    let body = format!("{before}{after}");
    if body.chars().any(char::is_numeric) && !body.chars().any(char::is_alphabetic) {
        return Vec::new();
    }

    let mut candidates = title_candidates(&screen.title);
    let mut nearby = candidates_in(&body, false);
    nearby.sort_by_key(|c| c.at.abs_diff(before.len()));
    candidates.append(&mut nearby);

    let in_full_names: HashSet<String> = candidates
        .iter()
        .filter(|c| c.text.contains(' '))
        .flat_map(|c| c.text.split(' ').map(key))
        .collect();
    candidates
        .into_iter()
        .map(|c| c.text)
        .filter(|text| {
            let key = key(text);
            !in_full_names.contains(&key) && seen.insert(key)
        })
        .take(MAX_NAMES)
        .collect()
}

/// Text that fills its whole window was probably cut inside a word.
fn drop_cut_word(text: &str, window: usize, at_end: bool) -> &str {
    if text.chars().count() < window {
        return text;
    }
    let cut = if at_end {
        text.rfind(char::is_whitespace).map(|i| &text[..i])
    } else {
        text.find(char::is_whitespace).map(|i| &text[i..])
    };
    cut.unwrap_or_default()
}

struct Candidate {
    text: String,
    at: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Its shape alone marks it as jargon, such as `useSettings` or `GPT4`.
    Jargon,
    Capitalised,
}

/// Windows titles end in the app's name, and a title with a single part is
/// often nothing but that name.
fn title_candidates(title: &str) -> Vec<Candidate> {
    let parts: Vec<&str> = TITLE_SEPARATOR.split(title).collect();
    match parts.split_last() {
        Some((_, documents)) if !documents.is_empty() => documents
            .iter()
            .flat_map(|part| candidates_in(part, true))
            .collect(),
        _ => Vec::new(),
    }
}

fn candidates_in(text: &str, is_title: bool) -> Vec<Candidate> {
    // Blanked to the same length, so that distances to the cursor stay right.
    let blank = |m: &str| " ".repeat(m.len());
    let text = URL_OR_EMAIL.replace_all(text, |m: &Captures| blank(&m[0]));
    let text = RUN.replace_all(&text, |m: &Captures| {
        if looks_like_secret(&m[0]) {
            blank(&m[0])
        } else {
            m[0].to_string()
        }
    });
    let tokens: Vec<(Range<usize>, Option<Kind>)> = TOKEN
        .find_iter(&text)
        .map(|m| (m.range(), kind(m.as_str())))
        .collect();
    let english = is_mostly_english(&text);

    let mut found = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let (range, token_kind) = &tokens[i];
        i += 1;
        match token_kind {
            None => {}
            Some(Kind::Jargon) => found.push(Candidate {
                text: text[range.clone()].to_string(),
                at: range.start,
            }),
            Some(Kind::Capitalised) => {
                let starts_sentence = !is_title && SENTENCE_START.is_match(&text[..range.start]);
                if starts_sentence && (!english || is_common(&text[range.clone()])) {
                    continue;
                }
                let mut end = range.end;
                let mut words = 1;
                while let Some((next, Some(Kind::Capitalised))) = tokens.get(i) {
                    if words == MAX_PHRASE_WORDS || &text[end..next.start] != " " {
                        break;
                    }
                    end = next.end;
                    words += 1;
                    i += 1;
                }
                let phrase = &text[range.start..end];
                // Two words in a row are rarely an accident of sound, so one odd spelling is enough.
                let is_name = words > 1 && !phrase.split(' ').all(is_ordinary)
                    || !phrase.split(' ').all(sounds_common);
                if is_name {
                    found.push(Candidate {
                        text: phrase.to_string(),
                        at: range.start,
                    });
                }
            }
        }
    }
    found.retain(|c| c.text.chars().count() <= MAX_NAME_CHARS);
    found
}

/// Which kind of name `token` could be by its shape, if any.
fn kind(token: &str) -> Option<Kind> {
    if token.contains('_') {
        return Some(Kind::Jargon);
    }
    let parts: Vec<&str> = token.split(['.', '-']).filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 {
        let has_name =
            parts.iter().all(|p| p.chars().count() >= 2) && !parts.iter().all(|p| is_common(p));
        return has_name.then_some(Kind::Jargon);
    }

    let chars: Vec<char> = token.chars().collect();
    let has_upper = chars.iter().any(|c| c.is_uppercase());
    if has_upper && chars.iter().any(|c| c.is_numeric()) {
        return Some(Kind::Jargon);
    }
    let singular = token.strip_suffix('s').unwrap_or(token);
    if singular.chars().all(char::is_uppercase) {
        let is_acronym = (3..=6).contains(&singular.chars().count()) && !is_common(token);
        return is_acronym.then_some(Kind::Jargon);
    }
    if chars[1..].iter().any(|c| c.is_uppercase()) {
        return (!sounds_common(token)).then_some(Kind::Jargon);
    }
    (chars.len() >= 3 && chars[0].is_uppercase()).then_some(Kind::Capitalised)
}

/// Counts short words too, unlike the check on a transcript: only the language
/// of a longer text is asked for here.
///
/// Sentence starts are only readable as names where the word list applies.
fn is_mostly_english(text: &str) -> bool {
    let (mut common, mut total) = (0, 0);
    for word in text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| w.len() >= 2 && w.chars().all(char::is_lowercase))
    {
        total += 1;
        common += usize::from(is_common(word));
    }
    common * 2 >= total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(title: &str, text: &str) -> Vec<String> {
        let (before, after) = text.split_once('|').unwrap_or((text, ""));
        let screen = ScreenText {
            title: title.to_string(),
            before_cursor: before.to_string(),
            after_cursor: after.to_string(),
        };
        screen_names(&screen, &["Kyber".to_string()]).names
    }

    #[test]
    fn finds_names_and_jargon() {
        assert_eq!(
            names("", "We render the notices with Zustand and useNotices."),
            ["useNotices", "Zustand"]
        );
        assert_eq!(
            names(
                "",
                "the hook calls encode_upload, tauri-specta and GPT4 over HTTP"
            ),
            ["HTTP", "GPT4", "tauri-specta", "encode_upload"]
        );
        assert_eq!(names("", "ask Kyber about it"), [""; 0]);
    }

    #[test]
    fn title_comes_first_then_what_is_nearest_the_cursor() {
        assert_eq!(
            names(
                "Hetzner invoice - Wordpad",
                "the Coolify server and |then a longer wait for Zustand"
            ),
            ["Hetzner", "Coolify", "Zustand"]
        );
    }

    #[test]
    fn drops_the_app_name_from_the_title() {
        assert_eq!(
            names("main.zig - Vercel - Zustand Code", ""),
            ["main.zig", "Vercel"]
        );
        assert_eq!(names("Zustand PowerShell", ""), [""; 0]);
    }

    #[test]
    fn drops_urls_emails_short_acronyms_and_secrets() {
        assert_eq!(
            names(
                "",
                "PS C:> see https://Zustand.dev or Rizky@Coolify.io, key sk_A1b2C3d4E5f6G7 or PR"
            ),
            [""; 0]
        );
    }

    #[test]
    fn drops_dashed_and_digit_led_secrets_and_links_without_a_scheme() {
        assert_eq!(
            names(
                "",
                "key XK4J9-P2MQ7-R8TW3 or 1234abCDEF5678 at github.com/foo and www.zustand.dev"
            ),
            [""; 0]
        );
    }

    #[test]
    fn a_long_link_does_not_skew_what_is_nearest_the_cursor() {
        let link = format!("https://example.com/{}", "a".repeat(80));
        assert_eq!(
            names(
                "",
                &format!("{link} the Zustand store |{} Coolify", "of it ".repeat(6))
            ),
            ["Zustand", "Coolify"]
        );
    }

    #[test]
    fn keeps_full_names_whole() {
        assert_eq!(
            names(
                "",
                "It came from Miroslav Klose. We thanked Klose and Miroslav."
            ),
            ["Miroslav Klose"]
        );
        assert_eq!(names("", "Ask Coolify first."), ["Coolify"]);
    }

    #[test]
    fn drops_what_sounds_or_reads_like_everyday_english() {
        for name in [
            "Klose",
            "Ruhl",
            "Fownd",
            "Shudwi",
            "Justin",
            "BottleNeq",
            "Pull Request",
            "Xpensive",
            "Bakhoff",
            "Obsidium",
            "Endpoynt",
            "Firepoynt",
            "WARNING",
        ] {
            assert_eq!(
                names("", &format!("we met {name} today")),
                [""; 0],
                "{name}"
            );
        }
        for name in [
            "Vercel",
            "Coolify",
            "Bybit",
            "Hyperliquid",
            "Zustand",
            "Superwhisper",
            "Siobhan Nguyen",
            "Wispr Flow",
        ] {
            assert_eq!(names("", &format!("we met {name} today")), [name]);
        }
    }

    #[test]
    fn a_sentence_start_counts_only_when_it_is_no_common_word_in_english_text() {
        assert_eq!(
            names(
                "",
                "The feed was late. Bybit came through. Nothing else did."
            ),
            ["Bybit"]
        );
        assert_eq!(
            names(
                "",
                "Selamat pagi semuanya. Tolong kirim berkasnya besok ya."
            ),
            [""; 0]
        );
    }

    #[test]
    fn a_field_of_numbers_gives_nothing() {
        assert_eq!(names("Hetzner invoice - Wordpad", "4111 1111|"), [""; 0]);
    }

    #[test]
    fn a_word_cut_by_the_window_is_left_out() {
        let filler = "a ".repeat(CHARS_BEFORE);
        let cut = format!("Zustand{}", &filler[..CHARS_BEFORE - 7]);
        assert_eq!(names("", &format!("{cut}|")), [""; 0]);
    }
}
