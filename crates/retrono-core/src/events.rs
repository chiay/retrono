use crate::audio::{DeviceInfo, OutputConfig, PlaybackState};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreCommand {
    OpenFiles(Vec<PathBuf>),
    QueueNext(PathBuf),
    TogglePlayPause,
    Stop,
    Seek(f64),
    NextTrack,
    PrevTrack,
    SetVolume(f32),
    ToggleMute,
    SelectDevice(OutputConfig),
    RefreshDevices,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CoreEvent {
    PlaybackUpdated(PlaybackState),
    DevicesUpdated(Vec<DeviceInfo>),
    Error(String),
}
