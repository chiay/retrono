use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Route {
    #[default]
    Home,
    Albums,
    Tracks,
    Artists,
    Composers,
    Compositions,
    Genres,
    Folders,
    Playlists,
    ListenLater,
    Tags,
    History,
    LiveRadio,
    Settings,
    AlbumDetail(i64),
    ArtistDetail(i64),
    Search,
    NowPlaying,
    DisplayMode,
    Dsp,
    CompositionDetail(i64),
}

impl Route {
    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Albums => "Albums",
            Self::Tracks => "Tracks",
            Self::Artists => "Artists",
            Self::Composers => "Composers",
            Self::Compositions => "Compositions",
            Self::Genres => "Genres",
            Self::Folders => "Folders",
            Self::Playlists => "Playlists",
            Self::ListenLater => "Listen Later",
            Self::Tags => "Tags",
            Self::History => "History",
            Self::LiveRadio => "Live Radio",
            Self::Settings => "Settings",
            Self::AlbumDetail(_) => "Album",
            Self::ArtistDetail(_) => "Artist",
            Self::Search => "Search",
            Self::NowPlaying => "Now Playing",
            Self::DisplayMode => "Display",
            Self::Dsp => "DSP",
            Self::CompositionDetail(_) => "Composition",
        }
    }

    pub fn nav_index(self) -> usize {
        match self {
            Self::Home => 0,
            Self::Albums => 1,
            Self::Tracks => 2,
            Self::Artists => 3,
            Self::Composers => 4,
            Self::Compositions => 5,
            Self::Genres => 6,
            Self::Folders => 7,
            Self::Playlists => 8,
            Self::ListenLater => 9,
            Self::Tags => 10,
            Self::History => 11,
            Self::LiveRadio => 12,
            Self::Settings => 13,
            Self::AlbumDetail(_) => 14,
            Self::ArtistDetail(_) => 15,
            Self::Search => 16,
            Self::NowPlaying => 17,
            Self::DisplayMode => 18,
            Self::Dsp => 19,
            Self::CompositionDetail(_) => 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default)]
    pub sidebar_collapsed: Option<bool>,
}
