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
