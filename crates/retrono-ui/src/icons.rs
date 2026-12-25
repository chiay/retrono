use gpui_kit::{assets::IconName, component::Icon, *};
use retrono_core::Route;

pub fn icon(name: IconName, size_px: f32, color: Rgba) -> impl IntoElement {
    Icon::new(name).size(px(size_px)).text_color(color)
}

pub fn route_icon(route: Route) -> IconName {
    match route {
        Route::Home => IconName::House,
        Route::Albums => IconName::Disc3,
        Route::Tracks => IconName::Music,
        Route::Artists => IconName::Users,
        Route::Composers => IconName::PenTool,
        Route::Compositions => IconName::BookOpen,
        Route::Genres => IconName::Album,
        Route::Folders => IconName::Folder,
        Route::Playlists => IconName::ListMusic,
        Route::ListenLater => IconName::Clock,
        Route::Tags => IconName::Tag,
        Route::History => IconName::AudioWaveform,
        Route::LiveRadio => IconName::Radio,
        Route::Settings => IconName::Settings,
        Route::AlbumDetail(_) => IconName::Disc3,
        Route::ArtistDetail(_) => IconName::Users,
        Route::Search => IconName::Search,
        Route::NowPlaying => IconName::Maximize2,
        Route::DisplayMode => IconName::Monitor,
        Route::Dsp => IconName::SlidersHorizontal,
        Route::CompositionDetail(_) => IconName::BookOpen,
    }
}
