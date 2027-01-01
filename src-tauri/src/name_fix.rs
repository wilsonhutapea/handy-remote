//! Puts a misheard name right from a list of names the user is known to use:
//! what is on screen, and what they corrected before. It works on the finished
//! transcript, so the names never leave the computer, and it only changes words
//! that are neither everyday English nor one of those names already.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::english::{is_common, is_ordinary, Sound};

const MAX_RUN_WORDS: usize = 3;
/// Anything shorter is one letter away from too many other words.
const MIN_LETTERS: usize = 4;
/// Consonants that speech recognition mixes up.
const SIMILAR_CONSONANTS: [&str; 6] = ["pbvf", "td", "kg", "sxj", "mn", "lr"];

static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\W_][\w'’\-.]*[^\W_]|[^\W_]").unwrap());

/// Replaces the runs of `text` that are a mishearing of one of `names`. Leaves
/// alone what is in `known`, which holds [`word_keys`] or [`known_keys`].
pub fn fix_names(text: &str, names: &[String], known: &HashSet<String>) -> String {
    if names.is_empty() {
        return text.to_string();
    }
    let names: Vec<(&str, Spelling)> = names.iter().map(|n| (&**n, Spelling::of(n))).collect();
    let words: Vec<Range<usize>> = WORD.find_iter(text).map(|m| m.range()).collect();
    let ordinary: Vec<bool> = words
        .iter()
        .map(|w| is_ordinary(&text[w.clone()]))
        .collect();
    let counted = count_words(text);

    let mut fixed = String::new();
    let mut copied = 0;
    let mut at = 0;
    while at < words.len() {
        let mut best: Option<(f64, usize, &str)> = None;
        for end in at..words.len().min(at + MAX_RUN_WORDS) {
            let heard = &text[words[at].start..words[end].end];
            if end > at && !is_plain_gap(&text[words[end - 1].end..words[end].start]) {
                break;
            }
            if ordinary[at..=end].iter().all(|ordinary| *ordinary) {
                continue;
            }
            let all_unusual = !ordinary[at..=end].contains(&true);
            let is_known = known.contains(&key(heard))
                || words[at..=end]
                    .iter()
                    .all(|word| known.contains(&key(&text[word.clone()])));
            let english = is_english_without(counted, heard);
            let may_guess = english && all_unusual && !is_known;
            let spelling = Spelling::of(heard);
            for (name, name_spelling) in &names {
                let Some(distance) = spelling.distance(name_spelling) else {
                    continue;
                };
                let allowed = if distance == 0.0 {
                    heard != *name && (english || !only_capitalises(heard, name))
                } else {
                    may_guess
                };
                if allowed && best.is_none_or(|(smallest, ..)| distance < smallest) {
                    best = Some((distance, end, name));
                }
            }
        }
        match best {
            Some((_, end, name)) => {
                fixed.push_str(&text[copied..words[at].start]);
                fixed.push_str(name);
                copied = words[end].end;
                at = end + 1;
            }
            None => at += 1,
        }
    }
    fixed.push_str(&text[copied..]);
    fixed
}

/// The form in which two spellings of one word are equal: its letters and
/// digits, in lower case.
pub fn key(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The keys of every word in `text`.
pub fn word_keys(text: &str) -> impl Iterator<Item = String> + '_ {
    WORD.find_iter(text).map(|word| key(word.as_str()))
}

/// The keys of `words`, as a whole and word by word.
pub fn known_keys<'a>(words: impl IntoIterator<Item = &'a String>) -> HashSet<String> {
    words
        .into_iter()
        .flat_map(|word| word_keys(word).chain([key(word)]))
        .collect()
}

/// Whether `heard` sounds or looks like `name`. That is enough when the user
/// made the change, and too little to change a word for them.
#[cfg(any(test, target_os = "windows"))]
pub fn sounds_or_looks_like(heard: &str, name: &str) -> bool {
    let (heard, name) = (Spelling::of(heard), Spelling::of(name));
    // Letters that only came off or on at the end are a half-typed word or a plural.
    let is_cut = heard.key.starts_with(&name.key) || name.key.starts_with(&heard.key);
    heard.distance(&name).is_some()
        || !is_cut && heard.spelling_distance(&name).is_some_and(|d| d <= 0.25)
}

/// Whether `text` is mostly English, going by the words around `heard`.
#[cfg(any(test, target_os = "windows"))]
pub fn is_english_around(text: &str, heard: &str) -> bool {
    is_english_without(count_words(text), heard)
}

struct Spelling {
    key: String,
    consonants: String,
}

impl Spelling {
    fn of(text: &str) -> Self {
        let key = key(text);
        Self {
            consonants: Sound::of(&key).consonants,
            key,
        }
    }

    /// How far apart two spellings are, from 0 to 1. `None` when they are too
    /// short to compare, or can't be one word.
    fn spelling_distance(&self, other: &Self) -> Option<f64> {
        let lengths = [&self.key, &other.key].map(|key| key.chars().count());
        let longest = lengths[0].max(lengths[1]);
        if lengths[0].min(lengths[1]) < MIN_LETTERS {
            return None;
        }
        if self.key == other.key {
            return Some(0.0);
        }
        // One digit off is another model, version or port.
        if [self, other]
            .iter()
            .any(|s| s.key.chars().any(char::is_numeric))
        {
            return None;
        }
        Some(strsim::levenshtein(&self.key, &other.key) as f64 / longest as f64)
    }

    /// As [`Self::spelling_distance`], and `None` too when they don't look and
    /// sound alike.
    fn distance(&self, other: &Self) -> Option<f64> {
        let distance = self.spelling_distance(other)?;
        if distance == 0.0 {
            return Some(distance);
        }
        let (ours, theirs) = (&self.consonants, &other.consonants);
        let sounds_same = ours == theirs && ours.len() >= 2 && distance <= 0.4;
        let sounds_close = ours.len() == theirs.len() && ours.len() >= 3 && distance <= 0.34 && {
            let mut different = ours.chars().zip(theirs.chars()).filter(|(a, b)| a != b);
            let first = different.next();
            different.next().is_none()
                && first.is_some_and(|(a, b)| {
                    SIMILAR_CONSONANTS
                        .iter()
                        .any(|group| group.contains(a) && group.contains(b))
                })
        };
        (sounds_same || sounds_close).then_some(distance)
    }
}

/// Whether two words with `gap` between them may be one name.
fn is_plain_gap(gap: &str) -> bool {
    gap.chars().all(|c| c == ' ')
}

/// How many words of `text` are English, and how many there are. Words of one
/// letter say nothing.
fn count_words(text: &str) -> (usize, usize) {
    text.split(|c: char| !c.is_alphabetic() && !"'’".contains(c))
        .map(|word| word.trim_matches(['\'', '’']))
        .filter(|word| word.chars().count() >= 2)
        .fold((0, 0), |(english, total), word| {
            // Any word of two letters counts as ordinary.
            let is_english = is_common(word) || word.chars().count() > 2 && is_ordinary(word);
            (english + usize::from(is_english), total + 1)
        })
}

/// The word lists only say what is unusual in English. The words in question
/// are no evidence of the language, neither is an even mix of the others, and a
/// single English word may be borrowed, as in "nonton film".
fn is_english_without((english, total): (usize, usize), heard: &str) -> bool {
    let (heard_english, heard_total) = count_words(heard);
    let (english, total) = (english - heard_english, total - heard_total);
    english >= 2 && english * 2 > total
}

/// Whether `capitalised` is `lower` with capitals at the start of its words.
pub fn only_capitalises(lower: &str, capitalised: &str) -> bool {
    let mut starts_word = true;
    lower.chars().count() == capitalised.chars().count()
        && lower.chars().zip(capitalised.chars()).all(|(l, c)| {
            let may_differ = std::mem::replace(&mut starts_word, l == ' ');
            l == c || may_differ && l.to_uppercase().next() == Some(c)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(text: &str, names: &[&str]) -> String {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let known = names.iter().flat_map(|n| word_keys(n)).collect();
        fix_names(text, &names, &known)
    }

    #[test]
    fn puts_misheard_names_right() {
        for (heard, name) in [
            ("Persel", "Vercel"),
            ("Colify", "Coolify"),
            ("Bibit", "Bybit"),
            ("Tori Specta", "tauri-specta"),
            ("zustand", "Zustand"),
            ("CTrader", "cTrader"),
            ("Whisperflow", "Wispr Flow"),
        ] {
            let text = |word| format!("Then we open {word}, and check the page.");
            assert_eq!(fix(&text(heard), &["Hetzner", name]), text(name));
        }
    }

    #[test]
    fn leaves_everyday_english_alone() {
        let text = "As a rule, close the door and back off when the link state says so. \
            The CDN is in southeast Asia, near our house, and its rules couldn't be stricter.";
        let names = [
            "Ruhl",
            "Klose",
            "Bakhoff",
            "Linkstat",
            "Seedian",
            "Souteast Asya",
            "Auer Haus",
            "Streikter",
        ];
        assert_eq!(fix(text, &names), text);
    }

    #[test]
    fn only_recases_in_other_languages() {
        let text = "tolong cek kode sama nonton artur di server zustand sama ctrader";
        let names = ["Kode", "Kodi", "Nontan", "Arthur", "cTrader"];
        assert_eq!(
            fix(text, &names),
            "tolong cek kode sama nonton artur di server zustand sama cTrader"
        );
        // Too short to tell the language.
        assert_eq!(fix("Artur.", &["Arthur"]), "Artur.");
    }

    #[test]
    fn leaves_names_that_are_known_already_alone() {
        let text = "We met Bibit at the Bybit office.";
        assert_eq!(fix(text, &["Bybit", "Bibit"]), text);

        let known = word_keys("the Bibit app").collect();
        assert_eq!(fix_names(text, &["Bybit".to_string()], &known), text);
    }

    #[test]
    fn digits_only_change_on_an_exact_match() {
        assert_eq!(
            fix(
                "We moved from gpt4o to GPT5 and Qwen3.",
                &["GPT-4o", "GPT6", "Qwen2"]
            ),
            "We moved from GPT-4o to GPT5 and Qwen3."
        );
    }

    #[test]
    fn a_run_does_not_cross_punctuation() {
        for gap in [". ", "\n", " (", " - ", "… ", ", "] {
            let text = format!("We fixed Tori{gap}Specta is the next one to look at.");
            assert_eq!(fix(&text, &["tauri-specta"]), text);
        }
    }

    #[test]
    fn a_short_dictation_is_judged_by_its_other_words() {
        for (text, fixed) in [
            ("Restart Colify now.", "Restart Coolify now."),
            ("I couldn't open Colify", "I couldn't open Coolify"),
            ("It isn't on Persel", "It isn't on Vercel"),
            ("Restart Colify.", "Restart Colify."),
            ("Deploy it to Persel.", "Deploy it to Vercel."),
            ("We use zustand.", "We use Zustand."),
            ("Colify.", "Colify."),
            ("Buka Persel.", "Buka Persel."),
            ("pakai zustand", "pakai zustand"),
            ("nonton film", "nonton film"),
            (
                "aku mau nonton film malam ini",
                "aku mau nonton film malam ini",
            ),
        ] {
            let names = [
                "Coolify",
                "Vercel",
                "Zustand",
                "Nonton",
                "Nontan",
                "Nonton Film",
            ];
            assert_eq!(fix(text, &names), fixed);
        }
    }

    #[test]
    fn the_closest_name_wins_and_the_rest_stays_as_it_was() {
        assert_eq!(
            fix(
                "  Ask «Colify», then Persel's page… ",
                &["Koolifi", "Coolify", "Vercel"]
            ),
            "  Ask «Coolify», then Persel's page… "
        );
    }
}
