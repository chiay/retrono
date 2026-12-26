use super::{empty_state, fmt_duration};
use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName, component::scroll::ScrollableElement as _, prelude::FluentBuilder, *,
};
use retrono_core::FolderEntry;
use std::path::PathBuf;
use std::sync::Arc;

pub fn render_folders(
    current: Option<&PathBuf>,
    entries: Arc<[FolderEntry]>,
    scroll_handle: &UniformListScrollHandle,
    layout: LayoutMetrics,
    palette: Palette,
    on_open_dir: impl Fn(Option<PathBuf>, &mut Window, &mut App) + Clone + 'static,
    on_play_file: impl Fn(PathBuf, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let show_format = layout.content_w >= 680.0;
    let pad = layout.page_pad();
    let header_path = current
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "Watched Folders".into());

    let mut header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Folders"),
        );

    if let Some(cur) = current {
        let parent = cur.parent().map(PathBuf::from);
        let cb_up = on_open_dir.clone();
        header = header.child(
            div()
                .id("fld-up")
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .text_xs()
                .text_color(palette.text_primary)
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| cb_up(parent.clone(), w, cx))
                .child(icon(IconName::ChevronLeft, 13.0, palette.text_primary))
                .child("Up"),
        );
        let cb_root = on_open_dir.clone();
        header = header.child(
            div()
                .id("fld-roots")
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .text_xs()
                .text_color(palette.text_secondary)
                .hover(|s| s.bg(palette.bg_hover))
                .on_click(move |_, w, cx| cb_root(None, w, cx))
                .child("Roots"),
        );
    }

    let body = if entries.is_empty() {
        empty_state(
            "No Folders or Audio Files",
            "Add a watched folder in Home or Settings to browse by directory.",
            palette,
        )
        .into_any_element()
    } else {
        let count = entries.len();
        let list_el = uniform_list("fld-list", count, move |range, _, _| {
            range
                .map(|idx| {
                    let entry = &entries[idx];
                    let p = entry.path.clone();
                    if entry.is_dir {
                        let cb = on_open_dir.clone();
                        div()
                            .id(("fld-entry", idx))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .w_full()
                            .min_w_0()
                            .gap_2p5()
                            .h(px(36.0))
                            .px_3()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(Some(p.clone()), w, cx))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(icon(IconName::Folder, 16.0, palette.accent_primary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(palette.text_primary)
                                    .child(entry.name.clone()),
                            )
                            .into_any_element()
                    } else {
                        let cb = on_play_file.clone();
                        div()
                            .id(("fld-entry", idx))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .w_full()
                            .min_w_0()
                            .gap_2p5()
                            .h(px(36.0))
                            .px_3()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(p.clone(), w, cx))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(icon(IconName::Music, 15.0, palette.text_secondary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(palette.text_primary)
                                    .child(entry.name.clone()),
                            )
                            .when(show_format, |el| {
                                el.child(
                                    div()
                                        .w(px(96.0))
                                        .flex_shrink_0()
                                        .overflow_hidden()
                                        .truncate()
                                        .text_xs()
                                        .text_color(palette.text_secondary)
                                        .child(entry.format_badge.clone().unwrap_or_default()),
                                )
                            })
                            .child(
                                div()
                                    .w(px(56.0))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(entry.duration_secs.map(fmt_duration).unwrap_or_default()),
                            )
                            .into_any_element()
                    }
                })
                .collect()
        })
        .size_full()
        .track_scroll(scroll_handle);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(list_el)
            .vertical_scrollbar(scroll_handle)
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(pad))
        .gap_3()
        .child(header)
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .truncate()
                .child(header_path),
        )
        .child(body)
}
