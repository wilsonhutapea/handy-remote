//! Learns a name from the way the user corrects it in the text they just
//! dictated. Only the name itself is kept: the text it was found in must never
//! reach a log, the history or the settings.

#[cfg(any(test, target_os = "windows"))]
mod detect;
#[cfg(target_os = "windows")]
mod watcher;

use std::collections::HashSet;

use tauri::{AppHandle, Emitter};

use crate::name_fix::{fix_names, key, known_keys};
use crate::settings::{get_settings, write_settings, AppSettings, PasteMethod};

/// Watch the field `pasted` just went into and learn from a correction there,
/// until `is_current` says that a newer dictation has started.
pub fn watch_paste(
    app: &AppHandle,
    pasted: String,
    is_current: impl Fn() -> bool + Clone + Send + 'static,
) {
    let settings = get_settings(app);
    if !settings.learn_corrections || settings.paste_method == PasteMethod::None {
        return;
    }
    #[cfg(target_os = "windows")]
    watcher::watch_in_background(app.clone(), pasted, is_current);
    #[cfg(not(target_os = "windows"))]
    let _ = (pasted, is_current);
}

/// `text` with the learned words put right. Custom words are matched more
/// loosely than these, which nobody has checked.
pub fn fix_learned_words(text: &str, settings: &AppSettings) -> String {
    let known = known_keys(settings.custom_words.iter().chain(&settings.learned_words));
    fix_names(text, &settings.learned_words, &known)
}

/// Adds `word` to the learned words. `false` when it is known already or the
/// user has removed it before.
#[cfg(any(test, target_os = "windows"))]
fn add_learned_word(settings: &mut AppSettings, word: &str) -> bool {
    let word_key = key(word);
    let is_known = [
        &settings.custom_words,
        &settings.learned_words,
        &settings.unlearned_words,
    ]
    .into_iter()
    .flatten()
    .any(|known| key(known) == word_key);
    if !is_known {
        settings.learned_words.push(word.to_string());
    }
    !is_known
}

fn remove_learned_word(settings: &mut AppSettings, word: &str) {
    let learned = settings.learned_words.len();
    settings.learned_words.retain(|learned| learned != word);
    if settings.learned_words.len() < learned {
        settings.unlearned_words.push(word.to_string());
    }
}

/// A word the user adds by hand is a custom word, however it was learned.
pub fn drop_learned_custom_words(settings: &mut AppSettings) {
    let custom: HashSet<String> = settings.custom_words.iter().map(|word| key(word)).collect();
    settings
        .learned_words
        .retain(|word| !custom.contains(&key(word)));
}

pub fn emit_learned_words_changed(app: &AppHandle) {
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({ "setting": "learned_words" }),
    );
}

/// Removes a learned word and remembers not to learn it again.
#[tauri::command]
#[specta::specta]
pub fn forget_learned_word(app: AppHandle, word: String) {
    let mut settings = get_settings(&app);
    remove_learned_word(&mut settings, &word);
    write_settings(&app, settings);
    emit_learned_words_changed(&app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    #[test]
    fn a_removed_word_is_not_learned_again() {
        let mut settings = get_default_settings();
        assert!(add_learned_word(&mut settings, "Coolify"));
        assert!(!add_learned_word(&mut settings, "coolify"));

        remove_learned_word(&mut settings, "Coolify");
        assert!(settings.learned_words.is_empty());
        assert!(!add_learned_word(&mut settings, "Coolify"));
        assert_eq!(settings.unlearned_words, ["Coolify"]);
    }

    #[test]
    fn a_word_added_by_hand_is_only_a_custom_word() {
        let mut settings = get_default_settings();
        add_learned_word(&mut settings, "Coolify");
        add_learned_word(&mut settings, "Bybit");
        settings.custom_words.push("coolify".to_string());
        drop_learned_custom_words(&mut settings);
        assert_eq!(settings.learned_words, ["Bybit"]);
        assert!(!add_learned_word(&mut settings, "Coolify"));
    }

    #[test]
    fn learned_words_do_not_touch_custom_words_or_everyday_english() {
        let mut settings = get_default_settings();
        settings.learned_words = vec!["Coolify".to_string(), "Ruhl".to_string()];
        settings.custom_words = vec!["Colify".to_string()];
        let text = "As a rule we open Colify and then Koolify.";
        assert_eq!(
            fix_learned_words(text, &settings),
            "As a rule we open Colify and then Coolify."
        );
    }
}
