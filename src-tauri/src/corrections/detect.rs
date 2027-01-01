//! Tells a corrected mishearing from any other edit.

use std::time::{Duration, Instant};

use crate::english::{is_ordinary, looks_like_secret, sounds_common};
use crate::name_fix::{is_english_around, only_capitalises, sounds_or_looks_like};

/// An edit that changed more recently may still be half typed.
const SETTLE_TIME: Duration = Duration::from_secs(2);
const MAX_RUN_WORDS: usize = 3;
const MAX_WORD_CHARS: usize = 40;

/// The text of one paste, followed through the user's edits.
pub struct Watch {
    pasted: String,
    /// The correction last seen, and since when.
    seen: Option<(Correction, Instant)>,
}

impl Watch {
    /// `None` if `pasted` isn't in `field`, or if `field` holds something that
    /// a correction of it couldn't be told from.
    pub fn start(pasted: &str, field: &str) -> Option<Self> {
        let (old, mut rest) = (words(pasted), words(field));
        if old.len() < 2 {
            return None;
        }
        let at = position(&rest, &old)?;
        rest.drain(at..at + old.len());
        let is_clear =
            position(&rest, &old).is_none() && find_correction(pasted, &rest.join(" ")).is_none();
        is_clear.then(|| Self {
            pasted: pasted.to_string(),
            seen: None,
        })
    }

    /// The word to learn, once its correction has stayed the same for
    /// [`SETTLE_TIME`]. The next correction is looked for in the corrected text.
    pub fn observe(&mut self, field: &str, now: Instant) -> Option<String> {
        let correction = find_correction(&self.pasted, field);
        let since = match self.seen.take() {
            Some((seen, since)) if correction.as_ref() == Some(&seen) => since,
            _ => now,
        };
        let correction = correction?;
        if now.duration_since(since) < SETTLE_TIME {
            self.seen = Some((correction, since));
            return None;
        }
        self.pasted = correction.text;
        Some(correction.word)
    }
}

#[derive(PartialEq)]
struct Correction {
    word: String,
    /// The pasted words with the correction in them.
    text: String,
}

/// What `pasted` was corrected to in `field`, if the only change is one run of
/// words that was replaced by a name it sounds like.
fn find_correction(pasted: &str, field: &str) -> Option<Correction> {
    let (old, new) = (words(pasted), words(field));
    if position(&new, &old).is_some() {
        return None;
    }

    let mut best: Option<((usize, usize), Correction)> = None;
    for start in 0..new.len() {
        let new = &new[start..];
        let kept = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        for replaced in 1..=MAX_RUN_WORDS.min(old.len() - kept) {
            // With nothing of the paste left, this could be any text.
            if replaced == old.len() {
                break;
            }
            for typed in 1..=MAX_RUN_WORDS.min(new.len().saturating_sub(kept)) {
                let (old_end, new_end) = (kept + replaced, kept + typed);
                // The same edit, counted with a word that didn't change.
                let is_padded = old[old_end - 1] == new[new_end - 1];
                if is_padded || !new[new_end..].starts_with(&old[old_end..]) {
                    continue;
                }
                let heard = old[kept..old_end].join(" ");
                let typed_words = new[kept..new_end].join(" ");
                let word = learnable(&heard, &typed_words).or_else(|| {
                    // "Rayner" alone sounds too much like everyday words, and
                    // with the surname it can be told from them.
                    let after = Some((kept, old_end + 1, new_end + 1));
                    let before = kept.checked_sub(1).map(|from| (from, old_end, new_end));
                    let mut sides = [after, before].into_iter().flatten();
                    sides.find_map(|(from, old_to, new_to)| {
                        let full = new.get(from..new_to)?;
                        let heard = old.get(from..old_to)?.join(" ");
                        is_all_capitalised(full).then(|| learnable(&heard, &full.join(" ")))?
                    })
                });
                let Some(word) = word else {
                    continue;
                };
                // The word lists can't tell a name from a word of another language.
                // A name on its own has no words around it to go by.
                if !is_english_around(pasted, &heard)
                    && !(is_all_capitalised(&old) && is_all_capitalised(&new[kept..new_end]))
                {
                    continue;
                }
                let size = (replaced, typed_words.chars().count());
                if best.as_ref().is_none_or(|(smallest, _)| size < *smallest) {
                    let mut text = old.clone();
                    text.splice(kept..old_end, [typed_words.as_str()]);
                    let text = text.join(" ");
                    best = Some((size, Correction { word, text }));
                }
            }
        }
    }
    best.map(|(_, correction)| correction)
}

/// `typed` as a word to learn, if it puts a mishearing right and won't pull
/// everyday English towards it.
fn learnable(heard: &str, typed: &str) -> Option<String> {
    let bare = |text: &str| {
        let bare = text.strip_suffix("'s").or(text.strip_suffix("’s"));
        bare.map(str::to_string)
    };
    let (word, heard) = match bare(typed) {
        Some(word) => {
            let without_s = heard.strip_suffix('s').map(str::to_string);
            let bare_heard = bare(heard).or(without_s);
            (word, bare_heard.unwrap_or_else(|| heard.to_string()))
        }
        None => {
            let heard = bare(heard).unwrap_or_else(|| heard.to_string());
            (typed.to_string(), heard)
        }
    };

    let is_name_like = word.chars().count() <= MAX_WORD_CHARS
        && word
            .chars()
            .all(|c| c.is_alphabetic() || " .-_'’&".contains(c));
    // Both parts have to be heard together, so one may sound like "rain".
    let parts: Vec<&str> = word.split(' ').collect();
    let is_full_name = parts.len() > 1 && is_all_capitalised(&parts);
    let is_everyday = word
        .split(|c: char| !c.is_alphabetic() && !"'’".contains(c))
        .all(is_ordinary)
        || !is_full_name && word.split(' ').all(sounds_common);
    // "Coolify you" is a name and an edit of the word after it.
    let has_everyday_part = word.contains(' ') && word.split(' ').any(is_ordinary);
    (is_name_like
        && word != heard
        && !only_capitalises(&word, &heard)
        && !looks_like_secret(&word)
        && sounds_or_looks_like(&heard, &word)
        && !is_everyday
        && !has_everyday_part)
        .then_some(word)
}

fn is_all_capitalised(words: &[&str]) -> bool {
    words
        .iter()
        .all(|word| word.starts_with(char::is_uppercase))
}

/// The words of `text` without the punctuation around them.
fn words(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect()
}

fn position(text: &[&str], run: &[&str]) -> Option<usize> {
    text.windows(run.len().max(1))
        .position(|words| words == run)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASTED: &str = "Then we open Colify and check the page. ";

    fn learned(pasted: &str, field: &str) -> Option<String> {
        find_correction(pasted, field).map(|correction| correction.word)
    }

    #[test]
    fn learns_a_corrected_mishearing() {
        for (pasted, field, word) in [
            (
                PASTED,
                "Then we open Coolify and check the page.",
                "Coolify",
            ),
            (
                PASTED,
                "Hi Rizky,\r\nThen we open Coolify, and check the page.\nBye",
                "Coolify",
            ),
            (
                "Ask Tori Specta first.",
                "Ask tauri-specta first.",
                "tauri-specta",
            ),
            ("I trade on Bibit", "I trade on Bybit", "Bybit"),
            ("we use zustand here", "we use Zustand here", "Zustand"),
            ("open cool if I now", "open Coolify now", "Coolify"),
            ("Persel's page is up", "Vercel's page is up", "Vercel"),
            ("It is (Colify) again", "It is (Coolify) again", "Coolify"),
            ("Persels page is up", "Vercel's page is up", "Vercel"),
            ("we use Superbase here", "we use Supabase here", "Supabase"),
        ] {
            assert_eq!(learned(pasted, field).as_deref(), Some(word), "{field}");
        }
    }

    #[test]
    fn finds_a_correction_at_either_end_of_the_paste() {
        assert_eq!(
            learned("Colify is down", "note: Coolify is down today").as_deref(),
            Some("Coolify")
        );
        assert_eq!(
            learned(
                "deploy it to Colify",
                "please deploy it to Coolify now thanks"
            )
            .as_deref(),
            Some("Coolify")
        );
    }

    #[test]
    fn other_edits_teach_nothing() {
        for field in [
            // Unchanged, continued, or gone.
            "Then we open Colify and check the page.",
            "Then we open Colify and check the page. Coolify is next.",
            "",
            "Coolify",
            // Words removed or added.
            "Then we open and check the page.",
            "Then we open Colify again and check the page.",
            "Then we open the Coolify dashboard and check the page.",
            // Half typed.
            "Then we open C and check the page.",
            "Then we open Coo and check the page.",
            // Rewritten.
            "Then we open Hetzner and check the page.",
            "Then we open the dashboard and check the page.",
            "Tomorrow somebody opens Coolify",
            // Two edits.
            "Then we open Coolify and check the site.",
            "Now we open Coolify and check the page.",
            "Then we open Coolify or check the page.",
            "Then we open Coolify UI and check the page.",
        ] {
            assert_eq!(learned(PASTED, field), None, "{field}");
        }
    }

    #[test]
    fn everyday_english_numbers_and_secrets_are_not_learned() {
        for (pasted, field) in [
            ("we close the ruel now", "we close the rule now"),
            ("as a rule we wait", "as a Ruhl we wait"),
            ("ask Close about it", "ask Klose about it"),
            ("open the Whisperflow app", "open the Wispr Flow app"),
            ("on port 8080 again", "on port 8081 again"),
            ("we use gpt4 here", "we use GPT4 here"),
            ("the key is abcd efgh", "the key is abcd/efgh+ab"),
            ("the key is hunter two", "the key is Hunter2x9K4mQ7z"),
        ] {
            assert_eq!(learned(pasted, field), None, "{field}");
        }
    }

    #[test]
    fn changes_at_the_end_of_a_name_are_not_learned() {
        for (pasted, field) in [
            ("we run Kubernetes here", "we run Kubernete here"),
            ("we use Hetzner here", "we use Hetzne here"),
            ("we trade on Bybit here", "we trade on Bybits here"),
            ("we open Vercel's page", "we open Vercel page"),
            ("we open Vercel page", "we open Vercel's page"),
        ] {
            assert_eq!(learned(pasted, field), None, "{field}");
        }
    }

    #[test]
    fn ordinary_words_of_another_language_are_not_learned() {
        for (pasted, field) in [
            ("Nonton film di rumah", "nonton film di rumah"),
            ("semua jalanya sudah macet", "semua jalannya sudah macet"),
            ("We say Nonton for watching", "We say nonton for watching"),
            ("nanton film", "nonton film"),
            ("Nanton film", "Nonton film"),
            ("Nanton Film", "nonton Film"),
        ] {
            assert_eq!(learned(pasted, field), None, "{field}");
        }
    }

    #[test]
    fn a_name_on_its_own_is_learned() {
        for (pasted, field, word) in [
            ("Reiner Siregar", "Rayner Siregar", "Rayner Siregar"),
            ("Reiner Siregar. ", "Hi Rayner Siregar.", "Rayner Siregar"),
            ("Open Colify.", "Open Coolify.", "Coolify"),
        ] {
            assert_eq!(learned(pasted, field).as_deref(), Some(word), "{field}");
        }
        assert!(Watch::start("Reiner Siregar", "Reiner Siregar").is_some());
    }

    #[test]
    fn a_name_that_sounds_common_is_learned_with_the_rest_of_it() {
        for (pasted, field, word) in [
            (
                "I met Reiner Siregar at the office",
                "I met Rayner Siregar at the office",
                Some("Rayner Siregar"),
            ),
            (
                "We asked about Siregar Reiner",
                "We asked about Siregar Rayner",
                Some("Siregar Rayner"),
            ),
            ("Ask Reiner about it", "Ask Rayner about it", None),
            (
                "We live in Our House here",
                "We live in Auer House here",
                None,
            ),
            (
                "I met Reiner at the office",
                "I met Rayner at the office",
                None,
            ),
        ] {
            assert_eq!(learned(pasted, field).as_deref(), word, "{field}");
        }
    }

    #[test]
    fn a_paste_of_one_word_has_nothing_to_hold_on_to() {
        assert!(Watch::start("Colify", "Colify").is_none());
        assert_eq!(learned("Colify", "Coolify"), None);
    }

    #[test]
    fn waits_until_the_edit_has_settled() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = Watch::start(PASTED, PASTED).unwrap();

        assert_eq!(
            watch.observe("Then we open Coolif and check the page.", at(1)),
            None
        );
        let corrected = "Then we open Coolify and check the page.";
        assert_eq!(watch.observe(corrected, at(2)), None);
        assert_eq!(watch.observe(corrected, at(3)), None);
        assert_eq!(watch.observe(corrected, at(4)).as_deref(), Some("Coolify"));
        // Learned once.
        assert_eq!(watch.observe(corrected, at(9)), None);
    }

    #[test]
    fn follows_one_correction_after_another() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = Watch::start("open Colify or Persel now", "open Colify or Persel now");
        let watch = watch.as_mut().unwrap();

        let first = "open Coolify or Persel now";
        watch.observe(first, at(1));
        assert_eq!(watch.observe(first, at(3)).as_deref(), Some("Coolify"));
        let second = "open Coolify or Vercel now";
        watch.observe(second, at(4));
        assert_eq!(watch.observe(second, at(6)).as_deref(), Some("Vercel"));
    }

    #[test]
    fn needs_the_paste_in_the_field_and_no_lookalike_next_to_it() {
        assert!(Watch::start(PASTED, "something else").is_none());
        assert!(Watch::start(PASTED, &format!("{PASTED} {PASTED}")).is_none());
        let lookalike = format!("Then we open Coolify and check the page. {PASTED}");
        assert!(Watch::start(PASTED, &lookalike).is_none());
        assert!(Watch::start(PASTED, &format!("Hello. {PASTED} Bye.")).is_some());
    }
}
