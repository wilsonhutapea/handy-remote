//! Names and jargon on screen when a dictation starts, to put misheard ones
//! right in its transcript. They live in memory for that one dictation: never
//! put them in a request, a log, the history or the settings.

#[cfg(any(test, target_os = "windows"))]
mod names;
#[cfg(target_os = "windows")]
mod reader;

use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::sync::Mutex;

use crate::managers::transcription::fail_open_text_transform;
use crate::name_fix::fix_names;

/// What one look at the screen gave. It has no `Debug`, so it can't end up in
/// a log.
pub struct ScreenNames {
    names: Vec<String>,
    /// Keys of every word on screen, which the user has spelt as they want it.
    on_screen: HashSet<String>,
}

/// The names for one dictation, which may still be on their way.
#[derive(Default)]
pub struct PendingNames(Option<Receiver<ScreenNames>>);

impl PendingNames {
    /// `transcript` with its misheard names put right, or as it was if a slow
    /// app hasn't given its names yet.
    pub fn fix(self, transcript: String) -> String {
        let Some(screen) = self.0.and_then(|receiver| receiver.try_recv().ok()) else {
            return transcript;
        };
        let started = std::time::Instant::now();
        let fixed = fail_open_text_transform(transcript.clone(), |text| {
            fix_names(&text, &screen.names, &screen.on_screen)
        });
        log::debug!(
            "Checked the transcript against {} names in {:?}; changed: {}",
            screen.names.len(),
            started.elapsed(),
            fixed != transcript
        );
        fixed
    }
}

/// The dictation being recorded. Each has its own channel, so a late result
/// can't reach a newer one.
static CURRENT: Mutex<PendingNames> = Mutex::new(PendingNames(None));

/// Start reading the focused window in the background. Call it before Handy
/// shows anything of its own. `known_words` are left as they are.
pub fn start_reading(known_words: Vec<String>) {
    #[cfg(target_os = "windows")]
    let names = PendingNames(reader::read_in_background(known_words));
    #[cfg(not(target_os = "windows"))]
    let names = {
        let _ = known_words;
        PendingNames::default()
    };
    replace_current(names);
}

/// Forget the current dictation's names.
pub fn discard() {
    replace_current(PendingNames::default());
}

/// Hand the names over to the recording that just stopped.
pub fn take_current() -> PendingNames {
    replace_current(PendingNames::default())
}

fn replace_current(names: PendingNames) -> PendingNames {
    let mut current = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *current, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    const HEARD: &str = "We open Colify and check the page.";
    const FIXED: &str = "We open Coolify and check the page.";

    #[test]
    fn lookalikes_on_screen_do_not_touch_everyday_english() {
        let screen = names::screen_names(
            &names::ScreenText {
                before_cursor: "we asked Ruhl, Klose, Bakhoff, Endpoynt, Linkstat, Seedian, \
                    Auer Haus, Souteast Asya and Hetzner about it. "
                    .to_string(),
                ..Default::default()
            },
            &[],
        );
        assert!(screen.names.contains(&"Hetzner".to_string()));
        let (sender, receiver) = channel();
        sender.send(screen).ok().unwrap();
        let text = "As a rule, close the endpoint and back off when the link state says so. \
            The CDN is in southeast Asia, near our house.";
        assert_eq!(PendingNames(Some(receiver)).fix(text.to_string()), text);
    }

    fn screen(name: &str) -> ScreenNames {
        ScreenNames {
            names: vec![name.to_string()],
            on_screen: HashSet::new(),
        }
    }

    #[test]
    fn names_that_are_not_ready_change_nothing() {
        let (sender, receiver) = channel();
        assert_eq!(PendingNames(Some(receiver)).fix(HEARD.to_string()), HEARD);
        assert!(sender.send(screen("Coolify")).is_err());
    }

    #[test]
    fn a_late_result_does_not_reach_the_next_dictation() {
        let (old_sender, old_receiver) = channel();
        let (new_sender, new_receiver) = channel();
        replace_current(PendingNames(Some(old_receiver)));
        replace_current(PendingNames(Some(new_receiver)));
        let _ = old_sender.send(screen("Kolify"));
        new_sender.send(screen("Coolify")).unwrap();

        assert_eq!(take_current().fix(HEARD.to_string()), FIXED);
        assert_eq!(take_current().fix(HEARD.to_string()), HEARD);
    }
}
