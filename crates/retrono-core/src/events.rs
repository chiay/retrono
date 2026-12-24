use crate::audio::SignalPath;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreCommand {
    TogglePlayPause,
    NextTrack,
    PrevTrack,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreEvent {
    PlaybackChanged { playing: bool },
    SignalPathChanged(SignalPath),
}
