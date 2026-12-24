use crate::{icons::icon, theme::Palette};
use gpui_kit::{assets::IconName, *};
use retrono_core::StorageRoot;

pub fn render_settings(
    roots: &[StorageRoot],
    scanning: bool,
    scanned_files: u64,
    scan_total: u64,
    palette: Palette,
    on_add_folder: impl Fn(&mut Window, &mut App) + 'static,
    on_remove_folder: impl Fn(i64, &mut Window, &mut App) + Clone + 'static,
    on_rescan: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut root_list = div().flex().flex_col().gap_2();
    if roots.is_empty() {
        root_list = root_list.child(
            div()
                .p_4()
                .rounded_md()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .text_sm()
                .text_color(palette.text_secondary)
                .child("No watched music folders configured."),
        );
    } else {
        for (idx, r) in roots.iter().enumerate() {
            let id = r.id;
            let cb = on_remove_folder.clone();
            root_list = root_list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .gap_3()
                    .rounded_md()
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .flex_1()
                            .min_w_0()
                            .child(icon(IconName::Folder, 16.0, palette.accent_primary))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(palette.text_primary)
                                    .child(r.path.to_string_lossy().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id(("rm-root", idx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(move |_, w, cx| cb(id, w, cx))
                            .child(icon(IconName::X, 14.0, palette.text_secondary)),
                    ),
            );
        }
    }

    div()
        .id("view-settings")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_8()
        .gap_6()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text_primary)
                .child("Settings · Storage"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("set-add-folder")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.accent_primary)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xFFFFFF))
                        .on_click(move |_, w, cx| on_add_folder(w, cx))
                        .child(icon(IconName::FolderOpen, 14.0, rgb(0xFFFFFF)))
                        .child("Add Watched Folder"),
                )
                .child(
                    div()
                        .id("set-rescan")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(palette.bg_surface)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .text_xs()
                        .text_color(palette.text_primary)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(move |_, w, cx| on_rescan(w, cx))
                        .child(icon(IconName::Radio, 14.0, palette.text_primary))
                        .child(if scanning {
                            if scan_total > 0 {
                                format!("Scanning ({scanned_files}/{scan_total})...")
                            } else {
                                "Scanning...".into()
                            }
                        } else {
                            "Rescan Library".into()
                        }),
                ),
        )
        .child(root_list)
}
