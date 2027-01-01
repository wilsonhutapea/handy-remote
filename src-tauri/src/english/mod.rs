//! Everyday English by spelling and by sound: what tells a name that can be
//! put right from one that only looks like a mistake.

use std::collections::HashSet;
use std::sync::LazyLock;

/// Keys, tokens and ids mix letters and digits, in one long part or in several
/// short ones. Nobody says them aloud, and they shouldn't be kept anywhere.
pub fn looks_like_secret(run: &str) -> bool {
    let is_mixed = |s: &str| s.chars().any(char::is_numeric) && s.chars().any(char::is_alphabetic);
    let mixed_lengths: Vec<usize> = run
        .split(['.', '-', '_', '/', '+', '='])
        .filter(|part| is_mixed(part))
        .map(|part| part.chars().count())
        .collect();
    // Base64 breaks at any of these; a path with a digit in it isn't a key.
    let joined: Vec<char> = run.chars().filter(|c| !"/+=".contains(*c)).collect();
    let is_base64 = joined.len() >= 16
        && joined.len() < run.chars().count()
        && joined.iter().any(|c| c.is_uppercase())
        && joined.iter().any(|c| c.is_lowercase())
        && joined
            .windows(2)
            .any(|pair| pair[0].is_numeric() && pair[1].is_alphabetic());
    is_base64
        || mixed_lengths.iter().any(|length| *length >= 12)
        || mixed_lengths.iter().filter(|length| **length >= 4).count() >= 2
}

struct Words {
    common: HashSet<&'static str>,
    /// Known by spelling only: by sound, rarer words match too many names.
    rarer: HashSet<&'static str>,
}

static WORDS: LazyLock<Words> = LazyLock::new(|| {
    let read = |list: &'static str| list.lines().filter(|line| !line.starts_with('#')).collect();
    Words {
        common: read(include_str!("common_words.txt")),
        rarer: read(include_str!("rarer_words.txt")),
    }
});

struct Sounds {
    common: HashSet<Sound>,
    /// Each word with its first sound, for the spelling comparison.
    by_first_sound: Vec<(Option<char>, &'static str)>,
}

static SOUNDS: LazyLock<Sounds> = LazyLock::new(|| Sounds {
    common: WORDS.common.iter().map(|word| Sound::of(word)).collect(),
    by_first_sound: WORDS
        .common
        .union(&WORDS.rarer)
        .map(|word| (Sound::of(word).consonants.chars().next(), *word))
        .collect(),
});

pub fn is_common(word: &str) -> bool {
    WORDS.common.contains(word.to_lowercase().as_str())
}

const ENDINGS: [&str; 14] = [
    "'s", "s", "es", "ed", "d", "ing", "er", "ly", "'ll", "'ve", "'re", "n't", "'t", "'d",
];

/// Whether `word` is spelt as an English word, rarer ones and their inflections
/// included, or is too short to be a name.
pub fn is_ordinary(word: &str) -> bool {
    let word = word.to_lowercase().replace('’', "'");
    let listed = |word: &str| WORDS.common.contains(word) || WORDS.rarer.contains(word);
    word.chars().count() < 3
        || listed(&word)
        || ENDINGS
            .iter()
            .filter_map(|ending| word.strip_suffix(ending))
            .any(listed)
}

/// Short words that speech runs into the word before: "should we" and "just
/// in" each sound like one name, and "back off" like Bakhoff. The other short
/// words that start with a vowel are compared by spelling, because by sound
/// they match too many names.
const TRAILING_BY_SOUND: [&str; 4] = ["we", "me", "to", "the"];
const PARTICLES_BY_SOUND: [&str; 2] = ["off", "up"];
const TRAILING_BY_SPELLING: [&str; 6] = ["it", "in", "on", "is", "us", "of"];

/// Whether `word` is two everyday words with one of them respelt, as in
/// "Endpoynt". A plain compound such as "Superwhisper" is a name,
/// and a respelt part under five letters sounds like too many words to tell.
fn is_misspelt_compound(word: &str) -> bool {
    let respelt = |part: &str| {
        part.chars().count() >= 5
            && !WORDS.common.contains(part)
            && !WORDS.rarer.contains(part)
            && SOUNDS.common.contains(&Sound::of(part))
    };
    let whole = |part: &str| part.len() >= 3 && WORDS.common.contains(part);
    let splits = || word.char_indices().map(|(at, _)| word.split_at(at));
    !splits().any(|(first, last)| whole(first) && whole(last))
        && splits()
            .any(|(first, last)| whole(first) && respelt(last) || respelt(first) && whole(last))
}

/// Whether `word` is an everyday English word, or could be heard or read as one.
pub fn sounds_common(word: &str) -> bool {
    let mut word = word.to_lowercase();
    // "Xpensive" is said "expensive".
    if word.starts_with('x') && !word[1..].starts_with(['a', 'e', 'i', 'o', 'u', 'y']) {
        word.insert(0, 'e');
    }
    let sound = Sound::of(&word);
    if WORDS.common.contains(word.as_str()) || SOUNDS.common.contains(&sound) {
        return true;
    }
    let common_before = |last: &str| {
        let first = sound.without_end(&Sound::of(last));
        first.is_some_and(|first| SOUNDS.common.contains(&first))
    };
    let ends_in_vowel = word.ends_with(['a', 'e', 'i', 'o', 'u', 'y']);
    let two_words = TRAILING_BY_SPELLING
        .iter()
        .filter_map(|last| word.strip_suffix(last))
        .any(|first| first.len() >= 3 && WORDS.common.contains(first))
        || ends_in_vowel && TRAILING_BY_SOUND.iter().any(|last| common_before(last))
        || !ends_in_vowel && PARTICLES_BY_SOUND.iter().any(|last| common_before(last));
    if two_words || is_misspelt_compound(&word) {
        return true;
    }

    let length = word.chars().count();
    let max_edits = match length {
        0..=4 => return false,
        5..=7 => 1,
        _ => 2,
    };
    let first_sound = sound.consonants.chars().next();
    SOUNDS.by_first_sound.iter().any(|(first, common)| {
        *first == first_sound
            && common.len().abs_diff(length) <= max_edits
            && strsim::levenshtein(common, &word) <= max_edits
    })
}

/// How a word sounds in English, roughly: its consonants, plus how many
/// syllables it has so that "Coolify" doesn't match "cliff". The `natural`
/// crate's Soundex keeps the first letter as written, so it misses Klose/close.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sound {
    pub consonants: String,
    syllables: usize,
}

impl Sound {
    pub fn of(word: &str) -> Self {
        let word = word.to_lowercase();
        let word = word
            .replace("ould", "ood")
            .replace("tion", "shun")
            .replace("sion", "shun")
            .replace("sch", "sk")
            .replace("tch", "ch")
            .replace("qu", "kw");
        let chars: Vec<char> = word.chars().collect();
        let is_vowel = |i: usize| match chars[i] {
            'a' | 'e' | 'i' | 'o' | 'u' => true,
            'y' => i > 0,
            _ => false,
        };

        let mut consonants = String::new();
        let mut syllables = 0;
        let mut after_vowel = false;
        let mut i = 0;
        while i < chars.len() {
            let next = chars.get(i + 1).copied();
            if is_vowel(i) {
                if i == 0 {
                    consonants.push('a');
                }
                let silent_e = chars[i] == 'e' && next.is_none() && !after_vowel && syllables > 0;
                if !after_vowel && !silent_e {
                    syllables += 1;
                }
                after_vowel = true;
                i += 1;
                continue;
            }

            let mut letter = [0; 4];
            let (code, used) = match (chars[i], next) {
                ('g', Some('h')) if i > 0 => ("", 2),
                ('p', Some('h')) => ("f", 2),
                ('s' | 'c', Some('h')) => ("x", 2),
                ('k', Some('n')) if i == 0 => ("n", 2),
                ('w', Some('r')) if i == 0 => ("r", 2),
                ('c', Some('e' | 'i' | 'y')) | ('s' | 'z', _) => ("s", 1),
                ('c' | 'k' | 'q', _) => ("k", 1),
                ('x', _) if i == 0 => ("s", 1),
                ('x', _) => ("ks", 1),
                ('h', _) if i > 0 => ("", 1),
                ('w', _) if i > 0 && !next.is_some_and(|c| "aeiou".contains(c)) => ("", 1),
                (c, _) => (&*c.encode_utf8(&mut letter), 1),
            };
            if !code.is_empty() {
                if after_vowel || !consonants.ends_with(code) {
                    consonants.push_str(code);
                }
                after_vowel = false;
            }
            i += used;
        }
        // The l of "people" is a syllable, though its written vowel is silent.
        if word.ends_with("le") && !word.ends_with("ele") && consonants.len() > 1 {
            let before = chars.len().checked_sub(3).map(|i| chars[i]);
            if before.is_some_and(|c| !"aeiouy".contains(c)) {
                syllables += 1;
            }
        }
        Self {
            consonants,
            syllables,
        }
    }

    /// What is left of this sound before `end`, if it ends in it.
    fn without_end(&self, end: &Sound) -> Option<Sound> {
        // A leading "a" only marks a first vowel, which is mid-word here.
        let end_consonants = end.consonants.trim_start_matches('a');
        let consonants = self.consonants.strip_suffix(end_consonants)?;
        let syllables = self.syllables.checked_sub(end.syllables)?;
        (consonants.len() >= 2 && syllables > 0).then(|| Sound {
            consonants: consonants.to_string(),
            syllables,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflections_and_contractions_are_ordinary() {
        for word in [
            "servers",
            "can't",
            "won’t",
            "Deploying",
            "server's",
            "couldn’t",
            "we'll",
            "k8",
        ] {
            assert!(is_ordinary(word), "{word}");
        }
        for word in ["Persel", "Colify", "zustand", "Bakhoff"] {
            assert!(!is_ordinary(word), "{word}");
        }
    }

    #[test]
    fn keys_are_secrets_and_paths_are_not() {
        for key in [
            "sk_A1b2C3d4E5f6G7",
            "XK4J9-P2MQ7-R8TW3",
            "aB3/xY9+kL2pQ7/rTzW8=",
            "1234abCDEF5678",
        ] {
            assert!(looks_like_secret(key), "{key}");
        }
        for name in ["src/useNotices2", "GPT-4o", "tauri-specta", "24/7"] {
            assert!(!looks_like_secret(name), "{name}");
        }
    }
}
