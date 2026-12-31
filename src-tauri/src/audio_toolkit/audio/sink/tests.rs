use super::{AudioFrameCallback, CaptureSink, CaptureVad, LevelCallback, VadPolicy};
use crate::audio_toolkit::vad::{VadFrame, VoiceActivityDetector};
use handy_recorder::{AudioChunk, Sink};
use std::sync::{mpsc, Arc, Mutex};

/// Keeps frames whose first sample is non-zero, and records how the sink
/// configured it.
#[derive(Default)]
struct ScriptedVad {
    frame_samples: usize,
    hangover: Arc<Mutex<Option<usize>>>,
    resets: Arc<Mutex<usize>>,
}

impl VoiceActivityDetector for ScriptedVad {
    fn push_frame<'a>(&'a mut self, frame: &'a [f32]) -> anyhow::Result<VadFrame<'a>> {
        Ok(if frame[0] != 0.0 {
            VadFrame::Speech(frame)
        } else {
            VadFrame::Noise
        })
    }

    fn frame_samples(&self) -> usize {
        self.frame_samples
    }

    fn set_hangover_frames(&mut self, frames: usize) {
        *self.hangover.lock().unwrap() = Some(frames);
    }

    fn reset(&mut self) {
        *self.resets.lock().unwrap() += 1;
    }
}

const FRAME: usize = 4;

struct Harness {
    sink: CaptureSink,
    ready: mpsc::Receiver<()>,
    silence: mpsc::Receiver<bool>,
    fed: Arc<Mutex<Vec<f32>>>,
    hangover: Arc<Mutex<Option<usize>>>,
    resets: Arc<Mutex<usize>>,
}

fn harness(policy: VadPolicy) -> Harness {
    let vad = ScriptedVad {
        frame_samples: FRAME,
        ..Default::default()
    };
    let hangover = Arc::clone(&vad.hangover);
    let resets = Arc::clone(&vad.resets);
    let fed = Arc::new(Mutex::new(Vec::new()));
    let on_audio: AudioFrameCallback = {
        let fed = Arc::clone(&fed);
        Arc::new(move |frame: &[f32]| fed.lock().unwrap().extend_from_slice(frame))
    };
    let on_levels: LevelCallback = Arc::new(|_| {});
    let (ready_tx, ready) = mpsc::channel();
    let (silence_tx, silence) = mpsc::channel();
    let sink = CaptureSink::new(
        CaptureVad::new(Box::new(vad), 10, 20),
        policy,
        on_levels,
        on_audio,
        ready_tx,
        silence_tx,
    );
    Harness {
        sink,
        ready,
        silence,
        fed,
        hangover,
        resets,
    }
}

fn chunk(samples: &[f32], valid_frames: usize) -> AudioChunk<'_> {
    AudioChunk {
        samples,
        sample_rate: 16_000,
        channels: 1,
        valid_frames,
    }
}

#[test]
fn readiness_fires_once_on_the_first_chunk() {
    let mut h = harness(VadPolicy::Disabled);
    assert!(h.ready.try_recv().is_err());

    h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
    h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));

    assert!(h.ready.try_recv().is_ok());
    // The sender is gone after the first chunk, so a second signal can't come.
    assert_eq!(h.ready.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn readiness_waiter_wakes_when_a_recording_ends_without_audio() {
    let h = harness(VadPolicy::Offline);
    let _ = h.sink.finish();
    assert!(h.ready.recv().is_err());
}

#[test]
fn disabled_vad_keeps_every_real_sample_and_drops_padding() {
    let mut h = harness(VadPolicy::Disabled);
    h.sink.process_chunk(chunk(&[1.0, 0.0, 2.0, 0.0], FRAME));
    // Final chunk: one real frame, three of zero padding.
    h.sink.process_chunk(chunk(&[3.0, 0.0, 0.0, 0.0], 1));

    let expected = vec![1.0, 0.0, 2.0, 0.0, 3.0];
    assert_eq!(*h.fed.lock().unwrap(), expected);
    assert_eq!(h.sink.finish().samples, expected);
    assert_eq!(
        *h.resets.lock().unwrap(),
        0,
        "a disabled policy leaves VAD alone"
    );
}

#[test]
fn a_recording_of_only_zeros_is_silent_input() {
    let mut h = harness(VadPolicy::Offline);
    h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
    h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
    assert!(h.sink.finish().input_silent);
}

#[test]
fn a_recording_stopped_before_any_audio_is_not_silent_input() {
    // A quick tap that ends before the device delivers its first chunk says
    // nothing about the microphone.
    let h = harness(VadPolicy::Offline);
    assert!(!h.sink.finish().input_silent);
}

#[test]
fn sound_counts_even_when_vad_drops_it() {
    let mut h = harness(VadPolicy::Offline);
    // Noise to the detector (its first sample is zero), but not silence.
    h.sink.process_chunk(chunk(&[0.0, 0.01, 0.0, 0.0], FRAME));
    let captured = h.sink.finish();
    assert!(captured.samples.is_empty());
    assert!(!captured.input_silent);
}

#[test]
fn a_recording_almost_entirely_zeros_is_silent_input_when_vad_keeps_nothing() {
    let mut h = harness(VadPolicy::Offline);
    // 9 of 10 frames, plus one zero in the blip: 37 of 40 samples.
    for _ in 0..9 {
        h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
    }
    h.sink.process_chunk(chunk(&[0.0, 0.01, 0.01, 0.01], FRAME));
    let captured = h.sink.finish();
    assert!(captured.samples.is_empty());
    assert!(captured.input_silent);
}

#[test]
fn without_speech_ninety_percent_zeros_is_the_silent_input_threshold() {
    for (ninth, zeros, silent) in [
        ([0.0, 0.01, 0.01, 0.0], 36, true),
        ([0.0, 0.01, 0.01, 0.01], 35, false),
    ] {
        let mut h = harness(VadPolicy::Offline);
        for _ in 0..8 {
            h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
        }
        h.sink.process_chunk(chunk(&ninth, FRAME));
        h.sink.process_chunk(chunk(&[0.0, 0.01, 0.01, 0.0], FRAME));
        assert_eq!(h.sink.finish().input_silent, silent, "{zeros} of 40 zeros");
    }
}

#[test]
fn a_quiet_live_microphone_is_not_silent_input() {
    let mut h = harness(VadPolicy::Offline);
    // A quiet noise floor has many exact zeros, but under 90%: 30 of 40 here.
    for _ in 0..10 {
        h.sink
            .process_chunk(chunk(&[0.0, 0.00003, 0.0, 0.0], FRAME));
    }
    let captured = h.sink.finish();
    assert!(captured.samples.is_empty());
    assert!(!captured.input_silent);
}

#[test]
fn mostly_zeros_is_not_silent_input_when_vad_keeps_audio() {
    // The Disabled policy keeps everything, so a blip there may be speech too.
    for policy in [VadPolicy::Offline, VadPolicy::Disabled] {
        let mut h = harness(policy);
        for _ in 0..19 {
            h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
        }
        h.sink.process_chunk(chunk(&[1.0; FRAME], FRAME));
        assert!(
            !h.sink.finish().input_silent,
            "{policy:?} kept audio, so the microphone works"
        );
    }
}

#[test]
fn vad_keeps_speech_frames_only() {
    let mut h = harness(VadPolicy::Offline);
    h.sink.process_chunk(chunk(&[1.0; FRAME], FRAME));
    h.sink.process_chunk(chunk(&[0.0; FRAME], FRAME));
    h.sink.process_chunk(chunk(&[2.0; FRAME], FRAME));

    let expected = [[1.0; FRAME], [2.0; FRAME]].concat();
    assert_eq!(*h.fed.lock().unwrap(), expected);
    assert_eq!(h.sink.finish().samples, expected);
}

#[test]
fn each_recording_resets_the_detector_with_its_policys_hangover() {
    let offline = harness(VadPolicy::Offline);
    assert_eq!(*offline.hangover.lock().unwrap(), Some(10));
    assert_eq!(*offline.resets.lock().unwrap(), 1);

    let streaming = harness(VadPolicy::Streaming);
    assert_eq!(*streaming.hangover.lock().unwrap(), Some(20));
    assert_eq!(*streaming.resets.lock().unwrap(), 1);
}

#[test]
fn finish_returns_the_detector_for_the_next_recording() {
    let h = harness(VadPolicy::Offline);
    let captured = h.sink.finish();
    assert_eq!(captured.vad.frame_samples(), FRAME);
    assert_eq!(captured.vad.hangover_for(VadPolicy::Streaming), 20);
}

/// 100 ms, so the 3 s limit is 30 chunks.
const TENTH: usize = 1_600;

fn feed_zeros(h: &mut Harness, samples: usize) {
    let zeros = [0.0; TENTH];
    for start in (0..samples).step_by(TENTH) {
        let len = TENTH.min(samples - start);
        h.sink.process_chunk(chunk(&zeros[..len], len));
    }
}

fn silence_changes(h: &Harness) -> Vec<bool> {
    h.silence.try_iter().collect()
}

#[test]
fn three_seconds_of_zeros_report_silence_once() {
    let mut h = harness(VadPolicy::Disabled);
    feed_zeros(&mut h, 47_999);
    assert!(silence_changes(&h).is_empty());

    feed_zeros(&mut h, 1);
    assert_eq!(silence_changes(&h), [true]);

    feed_zeros(&mut h, 96_000);
    assert!(silence_changes(&h).is_empty());
}

#[test]
fn returning_sound_ends_the_silence_and_a_new_run_reports_again() {
    let mut h = harness(VadPolicy::Disabled);
    feed_zeros(&mut h, 48_000);
    h.sink.process_chunk(chunk(&[0.0, 0.01, 0.0, 0.0], FRAME));
    assert_eq!(silence_changes(&h), [true, false]);

    // The two zeros after the sound already count.
    feed_zeros(&mut h, 47_997);
    assert!(silence_changes(&h).is_empty());
    feed_zeros(&mut h, 1);
    assert_eq!(silence_changes(&h), [true]);
}

#[test]
fn any_sound_restarts_the_zero_run() {
    let mut h = harness(VadPolicy::Disabled);
    for _ in 0..3 {
        feed_zeros(&mut h, 47_000);
        h.sink.process_chunk(chunk(&[0.00003; FRAME], FRAME));
    }
    assert!(silence_changes(&h).is_empty());
}

#[test]
fn padding_does_not_count_towards_the_zero_run() {
    let mut h = harness(VadPolicy::Disabled);
    feed_zeros(&mut h, 47_998);
    h.sink.process_chunk(chunk(&[0.0; FRAME], 1));
    assert!(silence_changes(&h).is_empty());
}

#[test]
fn silence_reports_end_with_the_recording() {
    let h = harness(VadPolicy::Offline);
    let _ = h.sink.finish();
    assert!(h.silence.recv().is_err());
}

/// 100 ms of audible sound that `ScriptedVad` rejects.
fn unrecognized_tenth() -> [f32; TENTH] {
    let mut samples = [0.25; TENTH];
    samples[0] = 0.0;
    samples
}

#[test]
fn a_long_recording_vad_rejects_entirely_comes_back_unfiltered() {
    for policy in [VadPolicy::Offline, VadPolicy::Streaming] {
        let mut h = harness(policy);
        let sound = unrecognized_tenth();
        for _ in 0..30 {
            h.sink.process_chunk(chunk(&sound, TENTH));
        }
        // Final chunk: two real samples, two of zero padding.
        h.sink.process_chunk(chunk(&[0.0, 0.5, 0.0, 0.0], 2));

        let mut expected = sound.repeat(30);
        expected.extend([0.0, 0.5]);
        assert!(h.fed.lock().unwrap().is_empty());
        let captured = h.sink.finish();
        assert!(captured.samples.is_empty());
        // Not `assert_eq!`: a failure would print 48,000 samples.
        assert!(captured.rejected == Some(expected), "{policy:?}");
    }
}

#[test]
fn a_rejected_recording_of_three_seconds_or_less_is_not_handed_back() {
    let mut h = harness(VadPolicy::Offline);
    for _ in 0..30 {
        h.sink.process_chunk(chunk(&unrecognized_tenth(), TENTH));
    }
    // Padding doesn't count towards the length.
    h.sink.process_chunk(chunk(&[0.0; FRAME], 0));
    assert!(h.sink.finish().rejected.is_none());
}

#[test]
fn a_rejected_recording_needs_only_one_sound_to_be_handed_back() {
    let mut h = harness(VadPolicy::Offline);
    feed_zeros(&mut h, 96_000);
    h.sink.process_chunk(chunk(&[0.0, 0.01, 0.0, 0.0], FRAME));
    let captured = h.sink.finish();
    assert!(captured.input_silent, "it still gets the silent notice");
    assert_eq!(captured.rejected.map(|r| r.len()), Some(96_004));

    let mut h = harness(VadPolicy::Offline);
    feed_zeros(&mut h, 96_000);
    assert!(h.sink.finish().rejected.is_none(), "all zeros");
}

#[test]
fn a_recording_vad_kept_any_of_is_not_handed_back_unfiltered() {
    let mut h = harness(VadPolicy::Offline);
    for _ in 0..40 {
        h.sink.process_chunk(chunk(&unrecognized_tenth(), TENTH));
    }
    h.sink.process_chunk(chunk(&[1.0; FRAME], FRAME));
    assert_eq!(h.sink.unfiltered.capacity(), 0, "the raw copy is freed");
    for _ in 0..40 {
        h.sink.process_chunk(chunk(&unrecognized_tenth(), TENTH));
    }
    assert_eq!(h.sink.unfiltered.capacity(), 0, "and not collected again");
    let captured = h.sink.finish();
    assert_eq!(captured.samples, [1.0; FRAME]);
    assert!(captured.rejected.is_none());
}
