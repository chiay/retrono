use gpui_kit::Window;
use retrono_core::{CoreCommand, PlaybackState};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct OsMediaControls {
    controls: Option<MediaControls>,
    last_track: Option<PathBuf>,
    last_playing: Option<bool>,
    last_sync: Instant,
}

impl OsMediaControls {
    pub fn new(window: &Window, cmd_tx: flume::Sender<CoreCommand>) -> Self {
        #[cfg(target_os = "windows")]
        let hwnd = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            HasWindowHandle::window_handle(window)
                .ok()
                .and_then(|h| match h.as_raw() {
                    RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
                    _ => None,
                })
        };
        #[cfg(not(target_os = "windows"))]
        let hwnd: Option<*mut std::ffi::c_void> = {
            let _ = window;
            None
        };

        let config = PlatformConfig {
            dbus_name: "org.retrono.player",
            display_name: "Retrono",
            hwnd,
        };

        let controls = match MediaControls::new(config) {
            Ok(mut mc) => {
                let attach_ok = mc
                    .attach(move |event: MediaControlEvent| {
                        let cmd = match event {
                            MediaControlEvent::Play => Some(CoreCommand::Play),
                            MediaControlEvent::Pause => Some(CoreCommand::Pause),
                            MediaControlEvent::Toggle => Some(CoreCommand::TogglePlayPause),
                            MediaControlEvent::Next => Some(CoreCommand::NextTrack),
                            MediaControlEvent::Previous => Some(CoreCommand::PrevTrack),
                            MediaControlEvent::Stop => Some(CoreCommand::Stop),
                            MediaControlEvent::SetPosition(pos) => {
                                Some(CoreCommand::Seek(pos.0.as_secs_f64()))
                            }
                            MediaControlEvent::SetVolume(vol) => Some(CoreCommand::SetVolume(vol as f32)),
                            _ => None,
                        };
                        if let Some(c) = cmd {
                            let _ = cmd_tx.send(c);
                        }
                    })
                    .is_ok();
                if attach_ok { Some(mc) } else { None }
            }
            Err(_) => None,
        };

        Self {
            controls,
            last_track: None,
            last_playing: None,
            last_sync: Instant::now() - Duration::from_secs(5),
        }
    }

    pub fn sync(&mut self, state: &PlaybackState) {
        let Some(mc) = self.controls.as_mut() else {
            return;
        };
        let track_path = state.current_track.as_ref().map(|t| t.path.clone());
        let track_changed = track_path != self.last_track;
        let play_changed = Some(state.playing) != self.last_playing;
        if !track_changed && !play_changed && self.last_sync.elapsed() < Duration::from_secs(1) {
            return;
        }

        if track_changed {
            if let Some(t) = state.current_track.as_ref() {
                let cover_url = t
                    .artwork_path
                    .as_ref()
                    .map(|p| format!("file://{}", p.to_string_lossy().replace('\\', "/")));
                let _ = mc.set_metadata(MediaMetadata {
                    title: Some(t.title.as_str()),
                    artist: t.artist.as_deref(),
                    album: t.album.as_deref(),
                    cover_url: cover_url.as_deref(),
                    duration: if t.duration_secs > 0.0 {
                        Some(Duration::from_secs_f64(t.duration_secs))
                    } else {
                        None
                    },
                });
            }
            self.last_track = track_path;
        }

        let pos = MediaPosition(Duration::from_secs_f64(state.position_secs.max(0.0)));
        let pb = if state.current_track.is_none() {
            MediaPlayback::Stopped
        } else if state.playing {
            MediaPlayback::Playing {
                progress: Some(pos),
            }
        } else {
            MediaPlayback::Paused {
                progress: Some(pos),
            }
        };
        let _ = mc.set_playback(pb);
        self.last_playing = Some(state.playing);
        self.last_sync = Instant::now();
    }
}
