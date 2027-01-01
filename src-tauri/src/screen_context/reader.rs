//! Reads the focused window's title and the text around its cursor.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use log::debug;

use super::names::{screen_names, ScreenText, CHARS_AFTER, CHARS_BEFORE};
use super::ScreenNames;
use crate::ui_automation::{Automation, Window};

/// A result older than this is dropped.
const TIME_LIMIT: Duration = Duration::from_millis(1500);
const RETRY_LIMIT: Duration = Duration::from_millis(900);
const RETRY_INTERVAL: Duration = Duration::from_millis(150);

/// A read stuck in a hung app blocks new ones, so threads can't pile up.
static READING: AtomicBool = AtomicBool::new(false);

struct ReadingGuard;

impl Drop for ReadingGuard {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}

pub fn read_in_background(known_words: Vec<String>) -> Option<Receiver<ScreenNames>> {
    let window = Window::focused()?;
    if READING.swap(true, Ordering::AcqRel) {
        debug!("Skipping screen context: the last read has not returned");
        return None;
    }
    let guard = ReadingGuard;
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let _guard = guard;
        let started = Instant::now();
        let screen = match read(&window, started) {
            Ok(Some(screen)) => screen,
            Ok(None) => return,
            Err(e) => {
                debug!("Couldn't read the screen context: {e}");
                return;
            }
        };
        let read_time = started.elapsed();
        let names = screen_names(&screen, &known_words);
        let elapsed = started.elapsed();
        debug!(
            "Screen context: {} names in {elapsed:?}, {read_time:?} of it reading",
            names.names.len()
        );
        if elapsed < TIME_LIMIT {
            // Fails when the dictation has already ended.
            let _ = sender.send(names);
        }
    });
    Some(receiver)
}

/// `None` when the focused field must not be read, or doesn't show in time.
fn read(window: &Window, started: Instant) -> windows::core::Result<Option<ScreenText>> {
    let automation = Automation::connect()?;
    loop {
        let field = automation.readable_field(window)?;
        let text = field
            .as_ref()
            .and_then(|field| field.text_around_cursor(CHARS_BEFORE, CHARS_AFTER).ok());
        // The first look makes a browser build its page for UI Automation.
        if text.is_none() && started.elapsed() < RETRY_LIMIT {
            std::thread::sleep(RETRY_INTERVAL);
            continue;
        }
        return Ok(field.map(|_| {
            let (before_cursor, after_cursor) = text.unwrap_or_default();
            ScreenText {
                title: window.title.clone(),
                before_cursor,
                after_cursor,
            }
        }));
    }
}
