//! Follows the field of the last paste through UI Automation.

use std::time::{Duration, Instant};

use log::debug;
use tauri::AppHandle;

use super::detect::Watch;
use super::{add_learned_word, emit_learned_words_changed};
use crate::overlay;
use crate::settings::{get_settings, write_settings};
use crate::ui_automation::{Automation, Field, Window};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const WATCH_TIME: Duration = Duration::from_secs(60);
/// The app needs a moment to take the paste, and a browser another one to
/// show its page to UI Automation for the first time.
const FIRST_READS: usize = 4;
/// Every poll reads the paste again, so a very long one isn't followed.
const MAX_PASTED_CHARS: usize = 4000;
/// Text read on each side on top of the length of the paste.
const MARGIN_CHARS: usize = 100;

pub fn watch_in_background(
    app: AppHandle,
    pasted: String,
    is_current: impl Fn() -> bool + Clone + Send + 'static,
) {
    let Some(window) = Window::focused() else {
        return;
    };
    if pasted.chars().count() > MAX_PASTED_CHARS {
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = watch(&app, &window, &pasted, is_current) {
            debug!("Stopped watching the pasted text: {e}");
        }
    });
}

fn watch(
    app: &AppHandle,
    window: &Window,
    pasted: &str,
    is_current: impl Fn() -> bool + Clone + Send + 'static,
) -> windows::core::Result<()> {
    let started = Instant::now();
    let automation = Automation::connect()?;
    let reach = pasted.chars().count() + MARGIN_CHARS;
    // `None` while text is selected: that text isn't in what was read.
    let read = |field: &Field| -> windows::core::Result<Option<String>> {
        if field.has_selection()? {
            return Ok(None);
        }
        let (before, after) = field.text_around_cursor(reach, reach)?;
        Ok(Some(before + &after))
    };

    let mut found = None;
    for _ in 0..FIRST_READS {
        // The first look makes a browser build its page for UI Automation.
        let field = automation.readable_field(window).ok().flatten();
        found = field.and_then(|field| {
            let text = read(&field).ok().flatten()?;
            Some((Watch::start(pasted, &text)?, field))
        });
        if found.is_some() {
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
        if !is_current() {
            return Ok(());
        }
    }
    let Some((mut watch, field)) = found else {
        debug!("Not watching the pasted text: it can't be read or told apart in its field");
        return Ok(());
    };

    while started.elapsed() < WATCH_TIME {
        std::thread::sleep(POLL_INTERVAL);
        if !is_current() {
            return Ok(());
        }
        // A busy app can fail to answer in time, so an error doesn't end the watch.
        let text = match field.is_focused(window) {
            Ok(false) => return Ok(()),
            Ok(true) => read(&field).ok().flatten(),
            Err(_) => None,
        };
        let Some(text) = text else {
            continue;
        };
        if let Some(word) = watch.observe(&text, Instant::now()) {
            learn(app, word, is_current.clone());
        }
    }
    Ok(())
}

fn learn(app: &AppHandle, word: String, is_current: impl Fn() -> bool + Send + 'static) {
    let mut settings = get_settings(app);
    if !settings.learn_corrections || !add_learned_word(&mut settings, &word) {
        return;
    }
    write_settings(app, settings);
    emit_learned_words_changed(app);
    debug!("Learned a word from a correction");
    overlay::show_learned_word(app, word, is_current);
}
