use super::{artwork_box, fmt_duration};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette, waveform::render_waveform_seekbar};
use gpui_kit::{
    assets::IconName,
    component::{scroll::ScrollableElement as _, tooltip::Tooltip},
    prelude::FluentBuilder,
    *,
};
use retrono_core::{LyricLine, NowPlayingEnrichment, PlaybackState};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NowPlayingTab {
    #[default]
    AlbumArt,
    Artist,
    Lyrics,
    Bio,
    Credits,
    Waveform,
}

impl NowPlayingTab {
    pub const ALL: &'static [Self] = &[
        Self::AlbumArt,
        Self::Waveform,
        Self::Artist,
        Self::Lyrics,
        Self::Bio,
        Self::Credits,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AlbumArt => "Album Art",
            Self::Waveform => "Waveform",
            Self::Artist => "Artist",
            Self::Lyrics => "Lyrics",
            Self::Bio => "Bio / Review",
            Self::Credits => "Credits",
        }
    }
}

pub fn active_lyric_index(synced: &[LyricLine], position_secs: f64) -> Option<usize> {
    if synced.is_empty() {
        return None;
    }
    let pos_ms = (position_secs.max(0.0) * 1000.0) as u64;
    Some(synced.iter().rposition(|l| l.time_ms <= pos_ms).unwrap_or(0))
}

/// Vertical scroll offset (`<= 0.0`) that centers `item` inside `viewport`,
/// clamped to `[-max_offset_y, 0.0]`.
pub fn centered_lyric_offset_y(
    viewport_top: f32,
    viewport_height: f32,
    item_top: f32,
    item_height: f32,
    max_offset_y: f32,
) -> f32 {
    if viewport_height <= 0.0 || max_offset_y <= 0.0 {
        return 0.0;
    }
    let viewport_center = viewport_top + viewport_height * 0.5;
    let item_center = item_top + item_height * 0.5;
    (viewport_center - item_center).clamp(-max_offset_y, 0.0)
}

#[allow(clippy::too_many_arguments)]
pub fn render_now_playing(
    playback: &PlaybackState,
    enrichment: Option<&NowPlayingEnrichment>,
    tab: NowPlayingTab,
    hover_ratio: Option<f32>,
    scrub_ratio: Option<f32>,
    lyrics_scroll: &ScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_tab: impl Fn(NowPlayingTab, &mut Window, &mut App) + Clone + 'static,
    on_display_mode: impl Fn(&mut Window, &mut App) + 'static,
    on_seek: impl Fn(f64, &mut Window, &mut App) + Clone + 'static,
    on_scrub: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_hover: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_lyrics_scroll: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let Some(track) = playback.current_track.as_ref() else {
        return div()
            .id("view-now-playing")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(layout.page_pad()))
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .id("np-display-btn")
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(palette.bg_surface)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .text_xs()
                            .text_color(palette.text_primary)
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| on_display_mode(w, cx))
                            .child(icon(IconName::Monitor, 13.0, palette.text_primary))
                            .child("Display Mode"),
                    ),
            )
            .child(super::empty_state(
                "Nothing Playing",
                "Play a track from your library to open the Now Playing stage.",
                palette,
            ))
            .into_any_element();
    };

    let mut tabs = div().flex().flex_wrap().items_center().gap_1p5();
    for (idx, &item) in NowPlayingTab::ALL.iter().enumerate() {
        let active = item == tab;
        let cb = on_tab.clone();
        tabs = tabs.child(
            div()
                .id(("np-tab", idx))
                .px_3()
                .py_1()
                .rounded_full()
                .cursor_pointer()
                .text_xs()
                .when(active, |el| {
                    el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                })
                .when(!active, |el| {
                    el.bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_color(palette.text_secondary)
                        .hover(|s| s.bg(palette.bg_hover))
                })
                .on_click(move |_, w, cx| cb(item, w, cx))
                .child(item.label()),
        );
    }

    let np_art_size = (layout.viewport_h - 320.0)
        .min(layout.content_w - 96.0)
        .clamp(180.0, 340.0);
    let np_pad = layout.hero_pad();
    let stage = match tab {
        NowPlayingTab::AlbumArt => div()
            .flex()
            .flex_col()
            .items_center()
            .gap_5()
            .child(artwork_box(track.artwork_path.as_deref(), np_art_size, false, palette))
            .into_any_element(),
        NowPlayingTab::Waveform => {
            let display_pos = scrub_ratio
                .filter(|_| playback.duration_secs > 0.0)
                .map(|r| r.clamp(0.0, 1.0) as f64 * playback.duration_secs)
                .unwrap_or(playback.position_secs);
            let metrics = div()
                .flex()
                .items_center()
                .gap_3()
                .when_some(track.lufs, |el, v| {
                    el.child(metric_pill("LUFS", format!("{v:.1}"), palette))
                })
                .when_some(track.true_peak_db, |el, v| {
                    el.child(metric_pill("True Peak", format!("{v:.1} dBTP"), palette))
                })
                .when_some(track.dynamic_range, |el, v| {
                    el.child(metric_pill("DR", format!("DR{}", v.round() as i32), palette))
                });
            div()
                .flex()
                .flex_col()
                .items_center()
                .w_full()
                .max_w(px(820.0))
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap_3()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(fmt_duration(display_pos))
                        .child(render_waveform_seekbar(
                            "np-waveform",
                            track.waveform.clone(),
                            playback.position_secs,
                            playback.duration_secs,
                            110.0,
                            -26.0,
                            palette,
                            hover_ratio,
                            scrub_ratio,
                            on_seek,
                            on_scrub,
                            on_hover,
                        ))
                        .child(fmt_duration(playback.duration_secs)),
                )
                .child(metrics)
                .into_any_element()
        }
        NowPlayingTab::Artist => info_panel(
            "Artist",
            track.artist.as_deref().unwrap_or("Unknown Artist"),
            "Open the artist page from your library to explore biographies, discography, and credits.",
            palette,
        )
        .into_any_element(),
        NowPlayingTab::Lyrics => {
            match enrichment.and_then(|e| e.lyrics.as_ref()) {
                Some(lyr) if !lyr.synced.is_empty() => {
                    let active_idx =
                        active_lyric_index(&lyr.synced, playback.position_secs).unwrap_or(0);
                    let mut col = div()
                        .id("np-lyrics-scroll")
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_h(px(340.0))
                        .overflow_y_scroll()
                        .track_scroll(lyrics_scroll)
                        .on_scroll(move |_, w, cx| on_lyrics_scroll(w, cx))
                        .p_5()
                        .gap_2();
                    for (li, line) in lyr.synced.iter().enumerate() {
                        let secs = line.time_ms as f64 / 1000.0;
                        let cb_seek = on_seek.clone();
                        let active = li == active_idx;
                        col = col.child(
                            div()
                                .id(("lrc-ln", li))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_color(if active {
                                    palette.accent_text
                                } else {
                                    palette.text_secondary
                                })
                                .when(active, |e| e.text_base().font_weight(FontWeight::SEMIBOLD))
                                .when(!active, |e| e.text_sm())
                                .on_click(move |_, w, cx| cb_seek(secs, w, cx))
                                .child(line.text.clone()),
                        );
                    }
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(620.0))
                        .max_h(px(340.0))
                        .overflow_hidden()
                        .rounded_lg()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(col)
                        .vertical_scrollbar(lyrics_scroll)
                        .into_any_element()
                }
                Some(lyr) if lyr.plain.as_deref().is_some_and(|s| !s.trim().is_empty()) => {
                    let mut col = div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p_5()
                        .gap_1p5();
                    for line in lyr.plain.as_deref().unwrap_or("").lines() {
                        col = col.child(
                            div()
                                .flex_shrink_0()
                                .text_sm()
                                .text_color(palette.text_secondary)
                                .child(if line.trim().is_empty() {
                                    " ".to_string()
                                } else {
                                    line.to_string()
                                }),
                        );
                    }
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(620.0))
                        .max_h(px(340.0))
                        .overflow_hidden()
                        .rounded_lg()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .child(col.overflow_y_scrollbar().id("np-plain-lyrics-scroll"))
                        .into_any_element()
                }
                _ => info_panel(
                    "Lyrics",
                    &track.title,
                    "No cached lyrics yet. Enable LRCLIB in Settings (or work offline with cached lyrics).",
                    palette,
                )
                .into_any_element(),
            }
        }
        NowPlayingTab::Bio => {
            let bio_opt = enrichment.and_then(|e| e.artist_bio.as_deref());
            let has_bio = bio_opt.is_some();
            let bio_text = bio_opt
                .unwrap_or("No cached biography yet. Enable Wikipedia in Settings to fetch artist bios.");
            let wiki_url = super::wikipedia_article_url(track.artist.as_deref().unwrap_or(""));
            div()
                .flex()
                .flex_col()
                .w_full()
                .max_w(px(620.0))
                .p_6()
                .gap_2()
                .rounded_lg()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.accent_text)
                        .child("Biography"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child(bio_text.to_string()),
                )
                .when(has_bio, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .pt_1()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child("Source:")
                            .child(
                                div()
                                    .id("np-wiki-link")
                                    .text_color(palette.accent_text)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&wiki_url))
                                    .child("Wikipedia"),
                            )
                            .child("· Licensed under")
                            .child(
                                div()
                                    .id("np-wiki-license-link")
                                    .text_color(palette.accent_text)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .on_click(|_, _, cx| cx.open_url(super::CC_BY_SA_4_URL))
                                    .child("CC BY-SA 4.0"),
                            ),
                    )
                })
                .into_any_element()
        }
        NowPlayingTab::Credits => {
            let creds = enrichment.map(|e| e.credits.as_slice()).unwrap_or(&[]);
            if creds.is_empty() {
                info_panel(
                    "Credits",
                    &track.title,
                    "No cached credits yet. Embedded tags and MusicBrainz credits appear here.",
                    palette,
                )
                .into_any_element()
            } else {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p_5()
                    .gap_1p5();
                for c in creds {
                    col = col.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .text_sm()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.text_primary)
                                    .child(c.person_name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(c.role_name.clone()),
                            ),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(560.0))
                    .max_h(px(340.0))
                    .overflow_hidden()
                    .rounded_lg()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .child(col.overflow_y_scrollbar().id("np-credits-scroll"))
                    .into_any_element()
            }
        }
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(np_pad))
        .gap_6()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(tabs)
                .child(
                    div()
                        .id("np-display-btn")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_3()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_xs()
                        .text_color(palette.text_primary)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_display_mode(w, cx))
                        .child(icon(IconName::Monitor, 13.0, palette.text_primary))
                        .child("Display Mode"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_5()
                .child(stage)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .max_w_full()
                                .overflow_hidden()
                                .text_center()
                                .truncate()
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(track.title.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .max_w_full()
                                .overflow_hidden()
                                .text_center()
                                .truncate()
                                .text_sm()
                                .text_color(palette.text_secondary)
                                .child(
                                    [
                                        track.artist.as_deref().unwrap_or("Unknown Artist"),
                                        track.album.as_deref().unwrap_or(""),
                                        &track.format.display_badge(),
                                    ]
                                    .into_iter()
                                    .filter(|s| !s.trim().is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                                ),
                        ),
                ),
        )
        .overflow_y_scrollbar()
        .id("view-now-playing")
        .into_any_element()
}

pub fn render_display_mode(
    playback: &PlaybackState,
    hover_ratio: Option<f32>,
    scrub_ratio: Option<f32>,
    layout: LayoutMetrics,
    palette: Palette,
    on_exit: impl Fn(&mut Window, &mut App) + 'static,
    on_prev: impl Fn(&mut Window, &mut App) + 'static,
    on_toggle_play: impl Fn(&mut Window, &mut App) + 'static,
    on_next: impl Fn(&mut Window, &mut App) + 'static,
    on_seek: impl Fn(f64, &mut Window, &mut App) + Clone + 'static,
    on_scrub: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
    on_hover: impl Fn(Option<f32>, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let display_pos = scrub_ratio
        .filter(|_| playback.duration_secs > 0.0)
        .map(|r| r.clamp(0.0, 1.0) as f64 * playback.duration_secs)
        .unwrap_or(playback.position_secs);
    let stack = layout.viewport_w < 860.0;
    let dm_pad = if stack { 24.0 } else { 40.0 };
    let dm_art_size = if stack {
        (layout.viewport_h - 360.0)
            .min(layout.viewport_w * 0.38)
            .clamp(120.0, 240.0)
    } else {
        (layout.viewport_h - 300.0)
            .min(layout.viewport_w * 0.36)
            .clamp(150.0, 320.0)
    };
    let play_icon = if playback.playing {
        IconName::Pause
    } else {
        IconName::Play
    };
    let play_tip = if playback.playing {
        "Pause (Space)"
    } else {
        "Play (Space)"
    };
    let (title, artist, album, art, badge, wf) = match playback.current_track.as_ref() {
        Some(t) => (
            t.title.clone(),
            t.artist.clone().unwrap_or_default(),
            t.album.clone().unwrap_or_default(),
            t.artwork_path.as_deref(),
            t.format.display_badge(),
            t.waveform.clone(),
        ),
        None => (
            "Nothing Playing".into(),
            String::new(),
            String::new(),
            None,
            String::new(),
            Arc::from([]),
        ),
    };
    let album_and_badge = [album.as_str(), badge.as_str()]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ");

    div()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .bg(palette.bg_base)
        .px(px(dm_pad))
        .pb(px(dm_pad))
        .pt_4()
        .gap_4()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .justify_end()
                .child(
                    div()
                        .id("dm-exit")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_3()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_xs()
                        .text_color(palette.text_primary)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_exit(w, cx))
                        .child(icon(IconName::Minimize2, 13.0, palette.text_primary))
                        .child("Exit Display"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .min_w_0()
                .when(stack, |el| el.flex_col())
                .items_center()
                .justify_center()
                .gap(px(if stack { 20.0 } else { 40.0 }))
                .child(artwork_box(art, dm_art_size, false, palette))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .when(!stack, |el| el.flex_1())
                        .when(stack, |el| el.w_full().items_center())
                        .min_w_0()
                        .max_w(px(560.0))
                        .gap_2()
                        .child(
                            div()
                                .w_full()
                                .when(stack, |e| e.text_center())
                                .truncate()
                                .text_3xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text_primary)
                                .child(title),
                        )
                        .when(!artist.is_empty(), |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .when(stack, |e| e.text_center())
                                    .truncate()
                                    .text_xl()
                                    .text_color(palette.text_secondary)
                                    .child(artist),
                            )
                        })
                        .when(!album_and_badge.is_empty(), |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .when(stack, |e| e.text_center())
                                    .truncate()
                                    .text_base()
                                    .text_color(palette.text_secondary)
                                    .child(album_and_badge),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .items_center()
                .w_full()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(dm_transport_btn(
                            "dm-prev",
                            IconName::SkipBack,
                            false,
                            "Previous Track",
                            palette,
                            on_prev,
                        ))
                        .child(dm_transport_btn(
                            "dm-play",
                            play_icon,
                            true,
                            play_tip,
                            palette,
                            on_toggle_play,
                        ))
                        .child(dm_transport_btn(
                            "dm-next",
                            IconName::SkipForward,
                            false,
                            "Next Track",
                            palette,
                            on_next,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .w_full()
                        .gap_4()
                        .text_sm()
                        .text_color(palette.text_secondary)
                        .child(fmt_duration(display_pos))
                        .child(render_waveform_seekbar(
                            "dm-waveform",
                            wf,
                            playback.position_secs,
                            playback.duration_secs,
                            56.0,
                            -26.0,
                            palette,
                            hover_ratio,
                            scrub_ratio,
                            on_seek,
                            on_scrub,
                            on_hover,
                        ))
                        .child(fmt_duration(playback.duration_secs)),
                ),
        )
}

fn dm_transport_btn(
    id: &'static str,
    name: IconName,
    primary: bool,
    tooltip: &'static str,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (btn_size, icon_size, color) = if primary {
        (40.0, 18.0, rgb(0xFFFFFF))
    } else {
        (32.0, 16.0, palette.text_primary)
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(btn_size))
        .rounded_full()
        .cursor_pointer()
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .when(primary, |el| el.bg(palette.accent_primary))
        .when(!primary, |el| {
            el.bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(icon(name, icon_size, color))
}

fn metric_pill(label: &'static str, value: String, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .text_xs()
        .child(div().text_color(palette.text_secondary).child(label))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(value),
        )
}

fn info_panel(
    heading: &'static str,
    title: &str,
    note: &'static str,
    palette: Palette,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(560.0))
        .p_6()
        .gap_2()
        .rounded_lg()
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent_text)
                .child(heading),
        )
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child(title.to_string()),
        )
        .child(div().text_sm().text_color(palette.text_secondary).child(note))
}

#[cfg(test)]
mod tests {
    use super::{active_lyric_index, centered_lyric_offset_y};
    use retrono_core::LyricLine;

    fn sample_lyrics() -> Vec<LyricLine> {
        vec![
            LyricLine {
                time_ms: 5_000,
                text: "First".into(),
            },
            LyricLine {
                time_ms: 12_500,
                text: "Second".into(),
            },
            LyricLine {
                time_ms: 20_000,
                text: "Third".into(),
            },
        ]
    }

    #[test]
    fn active_lyric_index_handles_boundaries() {
        assert_eq!(active_lyric_index(&[], 10.0), None);
        let lines = sample_lyrics();
        assert_eq!(active_lyric_index(&lines, -1.0), Some(0));
        assert_eq!(active_lyric_index(&lines, 0.0), Some(0));
        assert_eq!(active_lyric_index(&lines, 4.999), Some(0));
        assert_eq!(active_lyric_index(&lines, 5.0), Some(0));
        assert_eq!(active_lyric_index(&lines, 12.5), Some(1));
        assert_eq!(active_lyric_index(&lines, 19.9), Some(1));
        assert_eq!(active_lyric_index(&lines, 20.0), Some(2));
        assert_eq!(active_lyric_index(&lines, 99.0), Some(2));
    }

    #[test]
    fn centered_lyric_offset_clamps_to_bounds() {
        // viewport: top=100, height=300 (center=250), max_offset=500
        assert_eq!(centered_lyric_offset_y(100.0, 300.0, 120.0, 20.0, 500.0), 0.0);
        assert_eq!(
            centered_lyric_offset_y(100.0, 300.0, 440.0, 20.0, 500.0),
            -200.0
        );
        assert_eq!(
            centered_lyric_offset_y(100.0, 300.0, 900.0, 20.0, 500.0),
            -500.0
        );
        assert_eq!(centered_lyric_offset_y(100.0, 300.0, 400.0, 20.0, 0.0), 0.0);
        assert_eq!(centered_lyric_offset_y(100.0, 0.0, 400.0, 20.0, 500.0), 0.0);
    }
}
