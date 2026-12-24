use retrono_core::{SignalPath, SignalQuality, SignalStage};

#[derive(Default)]
pub struct AudioEngine {
    playing: bool,
}

impl AudioEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn toggle_play_pause(&mut self) -> bool {
        self.playing = !self.playing;
        self.playing
    }

    pub fn signal_path(&self) -> SignalPath {
        SignalPath {
            stages: vec![SignalStage {
                name: "Idle".into(),
                detail: "Audio engine stub (M1)".into(),
                quality: SignalQuality::Lossless,
            }],
            processing_speed: None,
            clipping: false,
        }
    }
}
