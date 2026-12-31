use std::sync::{mpsc, Arc};

use handy_recorder::{AudioChunk, Sink};

use crate::audio_toolkit::{
    audio::AudioVisualiser,
    constants,
    vad::{VadFrame, VoiceActivityDetector},
};

/// How 16 kHz mono frames should be filtered for one recording session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VadPolicy {
    /// Bypass VAD and forward every frame.
    Disabled,
    /// Current offline-tuned VAD profile.
    Offline,
    /// VAD profile with a longer post-speech tail for streaming-capable models.
    Streaming,
}

/// A single VAD engine plus the two hangover-tail lengths its smoothing wrapper
/// should use. The offline and streaming policies are never active
/// concurrently, so one detector is reconfigured per recording rather than
/// kept as two resident engines.
pub struct CaptureVad {
    detector: Box<dyn VoiceActivityDetector>,
    offline_hangover_frames: usize,
    streaming_hangover_frames: usize,
}

impl CaptureVad {
    pub fn new(
        detector: Box<dyn VoiceActivityDetector>,
        offline_hangover_frames: usize,
        streaming_hangover_frames: usize,
    ) -> Self {
        assert!(
            detector.frame_samples() > 0,
            "VAD frame size must be non-zero"
        );
        Self {
            detector,
            offline_hangover_frames,
            streaming_hangover_frames,
        }
    }

    /// Samples per detector frame; the recorder delivers chunks of this size.
    pub fn frame_samples(&self) -> usize {
        self.detector.frame_samples()
    }

    /// Post-speech hangover tail (in detector frames) for the given policy.
    /// `Disabled` never reaches the detector, so it maps to the offline value.
    fn hangover_for(&self, policy: VadPolicy) -> usize {
        match policy {
            VadPolicy::Streaming => self.streaming_hangover_frames,
            VadPolicy::Offline | VadPolicy::Disabled => self.offline_hangover_frames,
        }
    }
}

/// Receives spectrum levels for the recording overlay.
pub type LevelCallback = Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>;
/// Receives each 16 kHz mono frame that passes the recording's VAD policy, in
/// order. Used to feed live streaming transcription as audio arrives.
pub type AudioFrameCallback = Arc<dyn Fn(&[f32]) + Send + Sync + 'static>;

/// What a finished recording hands back.
pub struct CapturedAudio {
    /// 16 kHz mono samples that passed the VAD policy.
    pub samples: Vec<f32>,
    /// The device sent digital silence, e.g. a muted mic: every sample received
    /// (pre-VAD) was exactly zero, or at least `SILENT_INPUT_PERCENT` were and
    /// VAD kept nothing. False when no audio arrived at all.
    pub input_silent: bool,
    /// The unfiltered recording when VAD kept none of it, in case VAD missed
    /// speech. `None` if it is 3 s or shorter, or exactly zero throughout.
    pub rejected: Option<Vec<f32>>,
    /// The detector the recording borrowed, for the next one.
    pub vad: CaptureVad,
}

/// One recording's consumer of 16 kHz mono audio from handy-recorder. Runs on
/// the recorder's delivery thread, never the real-time audio thread, so it
/// can run VAD inline. Chunks are exactly one VAD frame long.
pub struct CaptureSink {
    vad: CaptureVad,
    policy: VadPolicy,
    visualizer: AudioVisualiser,
    on_levels: LevelCallback,
    on_audio: AudioFrameCallback,
    /// Signalled on the first chunk: the device is delivering audio. Silence
    /// counts; readiness is not speech.
    ready: Option<mpsc::Sender<()>>,
    /// Told when the device goes silent (`true`) and when sound returns (`false`).
    silence: mpsc::Sender<bool>,
    samples: Vec<f32>,
    /// Everything received, padding excluded; emptied once VAD keeps a frame.
    unfiltered: Vec<f32>,
    /// Samples received before VAD, padding excluded.
    received_samples: usize,
    /// How many of `received_samples` were exactly zero.
    zero_samples: usize,
    /// Consecutive exact zeros up to the latest sample received.
    zero_run: usize,
}

/// Below 100 because a muted device can still send a short blip.
const SILENT_INPUT_PERCENT: usize = 90;

/// This many zeros in a row (3 s) mean the microphone is silent.
const SILENT_RUN_SAMPLES: usize = 3 * constants::WHISPER_SAMPLE_RATE as usize;

/// A rejected recording is handed back only if longer than this (3 s).
const REJECTED_MIN_SAMPLES: usize = 3 * constants::WHISPER_SAMPLE_RATE as usize;

/// Spectrum window at 16 kHz: 32 ms, near the overlay's ~30 Hz refresh.
const VISUALIZER_WINDOW: usize = 512;
const VISUALIZER_BUCKETS: usize = 16;

impl CaptureSink {
    /// A sink for one recording. Resets the detector and applies the policy's
    /// hangover tail, so no state carries over from the previous recording.
    pub fn new(
        mut vad: CaptureVad,
        policy: VadPolicy,
        on_levels: LevelCallback,
        on_audio: AudioFrameCallback,
        ready: mpsc::Sender<()>,
        silence: mpsc::Sender<bool>,
    ) -> Self {
        if policy != VadPolicy::Disabled {
            let hangover = vad.hangover_for(policy);
            vad.detector.set_hangover_frames(hangover);
            vad.detector.reset();
        }
        Self {
            vad,
            policy,
            visualizer: AudioVisualiser::new(
                constants::WHISPER_SAMPLE_RATE,
                VISUALIZER_WINDOW,
                VISUALIZER_BUCKETS,
                400.0,
                4000.0,
            ),
            on_levels,
            on_audio,
            ready: Some(ready),
            silence,
            samples: Vec::new(),
            unfiltered: Vec::new(),
            received_samples: 0,
            zero_samples: 0,
            zero_run: 0,
        }
    }

    /// The detector, from a sink that never recorded (its start failed).
    pub fn into_vad(self) -> CaptureVad {
        self.vad
    }

    /// Hands back the recording and the detector. Logs what VAD still held
    /// back when the recording stopped.
    pub fn finish(self) -> CapturedAudio {
        // Diagnostic for audio still withheld when capture stopped; it is not
        // conclusive in either direction.
        if self.policy != VadPolicy::Disabled {
            if let Some(report) = self.vad.detector.tail_report() {
                log::debug!(
                    "VAD at stop: withheld tail {} frames (~{}ms, {} voiced), in_speech={}, onset_counter={}, hangover_counter={}",
                    report.withheld_frames,
                    report.withheld_frames * self.vad.frame_samples() * 1000
                        / constants::WHISPER_SAMPLE_RATE as usize,
                    report.withheld_voiced_frames,
                    report.in_speech,
                    report.onset_counter,
                    report.hangover_counter
                );
            }
        }
        let worth_keeping = self.unfiltered.len() > REJECTED_MIN_SAMPLES
            && self.zero_samples < self.received_samples;
        CapturedAudio {
            input_silent: self.input_silent(),
            rejected: worth_keeping.then_some(self.unfiltered),
            samples: self.samples,
            vad: self.vad,
        }
    }

    fn input_silent(&self) -> bool {
        // Audio VAD kept may be speech, so then only all zeros count.
        let required_percent = if self.samples.is_empty() {
            SILENT_INPUT_PERCENT
        } else {
            100
        };
        self.received_samples > 0
            && self.zero_samples * 100 >= self.received_samples * required_percent
    }

    /// Reports only changes, to keep the delivery thread cheap.
    fn track_zero_run(&mut self, real: &[f32], zeros: usize) {
        let was_silent = self.zero_run >= SILENT_RUN_SAMPLES;
        if zeros == real.len() {
            self.zero_run += zeros;
        } else {
            self.zero_run = real.iter().rev().take_while(|&&s| s == 0.0).count();
        }
        let silent = self.zero_run >= SILENT_RUN_SAMPLES;
        if silent != was_silent {
            let _ = self.silence.send(silent);
        }
    }

    fn emit(samples: &mut Vec<f32>, on_audio: &AudioFrameCallback, frame: &[f32]) {
        samples.extend_from_slice(frame);
        on_audio(frame);
    }
}

impl Sink for CaptureSink {
    fn process_chunk(&mut self, chunk: AudioChunk<'_>) {
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(());
        }

        // Mono by construction: the recorder mixes down or picks one channel.
        let real = &chunk.samples[..chunk.valid_frames];
        self.received_samples += real.len();
        let zeros = real.iter().filter(|&&s| s == 0.0).count();
        self.zero_samples += zeros;
        self.track_zero_run(real, zeros);

        if let Some(levels) = self.visualizer.feed(real) {
            (self.on_levels)(levels);
        }

        if self.policy == VadPolicy::Disabled {
            Self::emit(&mut self.samples, &self.on_audio, real);
            return;
        }

        if self.samples.is_empty() {
            self.unfiltered.extend_from_slice(real);
        }

        // The detector needs whole frames, so the final chunk goes in with its
        // zero padding; at most one frame of silence reaches the recording.
        match self
            .vad
            .detector
            .push_frame(chunk.samples)
            .unwrap_or(VadFrame::Speech(chunk.samples))
        {
            VadFrame::Speech(frame) => {
                // Frees it, so a dictation never holds two copies of its audio.
                self.unfiltered = Vec::new();
                Self::emit(&mut self.samples, &self.on_audio, frame);
            }
            VadFrame::Noise => {}
        }
    }
}

#[cfg(test)]
mod tests;
