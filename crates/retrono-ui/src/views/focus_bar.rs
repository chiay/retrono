use crate::{icons::icon, layout::LayoutMetrics, theme::Palette};
use gpui_kit::{
    assets::IconName, component::scroll::ScrollableElement as _, prelude::FluentBuilder, *,
};
use retrono_core::{FocusFacet, FocusFacetsSummary, FocusLogic, FocusQuery};

fn focus_body_max_h(viewport_h: f32) -> f32 {
    (viewport_h * 0.35).clamp(120.0, 240.0)
}

#[allow(clippy::too_many_arguments)]
pub fn render_focus_bar(
    open: bool,
    query: &FocusQuery,
    facets: &FocusFacetsSummary,
    decades: &[(i32, u32)],
    layout: LayoutMetrics,
    palette: Palette,
    on_toggle_open: impl Fn(&mut Window, &mut App) + 'static,
    on_cycle_facet: impl Fn(FocusFacet, &mut Window, &mut App) + Clone + 'static,
    on_toggle_logic: impl Fn(&mut Window, &mut App) + 'static,
    on_clear: impl Fn(&mut Window, &mut App) + 'static,
    on_bookmark: impl Fn(&mut Window, &mut App) + 'static,
    on_save_smart: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let active_count = query.criteria.len();
    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("focus-toggle")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2p5()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .when(open || active_count > 0, |el| {
                            el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
                        })
                        .when(!open && active_count == 0, |el| {
                            el.bg(palette.bg_surface)
                                .border_1()
                                .border_color(palette.border_subtle)
                                .text_color(palette.text_primary)
                                .hover(|s| s.bg(palette.bg_hover))
                        })
                        .on_click(move |_, w, cx| on_toggle_open(w, cx))
                        .child(icon(
                            IconName::Search,
                            12.0,
                            if open || active_count > 0 {
                                rgb(0xFFFFFF)
                            } else {
                                palette.text_secondary
                            },
                        ))
                        .child(if active_count > 0 {
                            format!("Focus ({active_count})")
                        } else {
                            "Focus".into()
                        }),
                )
                .when(active_count > 0, |el| {
                    el.child(small_btn(
                        "focus-logic".into(),
                        query.logic.label(),
                        true,
                        false,
                        palette,
                        on_toggle_logic,
                    ))
                    .child(small_btn(
                        "focus-clear".into(),
                        "Clear",
                        false,
                        false,
                        palette,
                        on_clear,
                    ))
                }),
        )
        .when(active_count > 0, |el| {
            el.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(small_btn(
                        "focus-bm".into(),
                        "Bookmark",
                        false,
                        false,
                        palette,
                        on_bookmark,
                    ))
                    .child(small_btn(
                        "focus-sp".into(),
                        "Save Smart Playlist",
                        false,
                        false,
                        palette,
                        on_save_smart,
                    )),
            )
        });

    if !open {
        return div().flex().flex_col().gap_2().child(header);
    }

    let mut format_row = div().flex().flex_wrap().items_center().gap_1();
    let fmts: Vec<String> = if facets.formats.is_empty() {
        vec!["FLAC".into(), "WAV".into(), "ALAC".into(), "DSD".into(), "MP3".into()]
    } else {
        facets.formats.clone()
    };
    for (i, f) in fmts.into_iter().enumerate() {
        let facet = FocusFacet::Format(f.clone());
        let state = query.facet_state(&facet);
        let cb = on_cycle_facet.clone();
        format_row = format_row.child(facet_chip(("ff", i).into(), f, state, palette, move |w, cx| {
            cb(facet.clone(), w, cx);
        }));
    }

    let mut tech_row = div().flex().flex_wrap().items_center().gap_1();
    for (i, sr) in [44_100u32, 48_000, 88_200, 96_000, 192_000].into_iter().enumerate() {
        let facet = FocusFacet::SampleRate(sr);
        let state = query.facet_state(&facet);
        let label = facet.label();
        let cb = on_cycle_facet.clone();
        tech_row = tech_row.child(facet_chip(("fsr", i).into(), label, state, palette, move |w, cx| {
            cb(facet.clone(), w, cx);
        }));
    }
    for (i, bd) in [16u8, 24, 32].into_iter().enumerate() {
        let facet = FocusFacet::BitDepth(bd);
        let state = query.facet_state(&facet);
        let label = facet.label();
        let cb = on_cycle_facet.clone();
        tech_row = tech_row.child(facet_chip(("fbd", i).into(), label, state, palette, move |w, cx| {
            cb(facet.clone(), w, cx);
        }));
    }
    for (i, dr) in [8u8, 10, 12, 14].into_iter().enumerate() {
        let facet = FocusFacet::MinDynamicRange(dr);
        let state = query.facet_state(&facet);
        let label = facet.label();
        let cb = on_cycle_facet.clone();
        tech_row = tech_row.child(facet_chip(("fdr", i).into(), label, state, palette, move |w, cx| {
            cb(facet.clone(), w, cx);
        }));
    }
    for (i, facet) in [FocusFacet::Played(true), FocusFacet::Played(false), FocusFacet::Favorite(true)]
        .into_iter()
        .enumerate()
    {
        let state = query.facet_state(&facet);
        let label = facet.label();
        let cb = on_cycle_facet.clone();
        tech_row = tech_row.child(facet_chip(("fst", i).into(), label, state, palette, move |w, cx| {
            cb(facet.clone(), w, cx);
        }));
    }

    let mut genre_row = div().flex().flex_wrap().items_center().gap_1();
    for (i, g) in facets.genres.iter().take(12).enumerate() {
        let facet = FocusFacet::Genre(g.clone());
        let state = query.facet_state(&facet);
        let cb = on_cycle_facet.clone();
        genre_row = genre_row.child(facet_chip(
            ("fg", i).into(),
            g.clone(),
            state,
            palette,
            move |w, cx| cb(facet.clone(), w, cx),
        ));
    }
    for (i, tg) in facets.tags.iter().take(8).enumerate() {
        let facet = FocusFacet::Tag(tg.id, tg.name.clone());
        let state = query.facet_state(&facet);
        let label = facet.label();
        let cb = on_cycle_facet.clone();
        genre_row = genre_row.child(facet_chip(
            ("ftag", i).into(),
            label,
            state,
            palette,
            move |w, cx| cb(facet.clone(), w, cx),
        ));
    }

    let hist_max = decades.iter().map(|&(_, c)| c).max().unwrap_or(1).max(1) as f32;
    let mut hist = div().flex().flex_wrap().items_end().gap_1().min_h(px(44.0));
    for (i, &(dec, cnt)) in decades.iter().enumerate() {
        let facet = FocusFacet::YearRange(dec, dec + 9);
        let state = query.facet_state(&facet);
        let h = ((cnt as f32 / hist_max) * 28.0).max(4.0);
        let cb = on_cycle_facet.clone();
        let bar_col = match state {
            Some(false) => palette.accent_primary,
            Some(true) => palette.error_bg,
            None => palette.border_subtle,
        };
        hist = hist.child(
            div()
                .id(("fdec", i))
                .flex()
                .flex_col()
                .items_center()
                .gap_0p5()
                .cursor_pointer()
                .on_click(move |_, w, cx| cb(facet.clone(), w, cx))
                .child(div().w(px(28.0)).h(px(h)).rounded_sm().bg(bar_col))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(format!("{dec}s")),
                ),
        );
    }

    let logic_hint = match query.logic {
        FocusLogic::And => "Click chip: Include -> Exclude -> Clear (AND)",
        FocusLogic::Or => "Click chip: Include -> Exclude -> Clear (OR)",
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(header)
        .child(
            div()
                .max_h(px(focus_body_max_h(layout.viewport_h)))
                .rounded_lg()
                .bg(palette.bg_surface)
                .border_1()
                .border_color(palette.border_subtle)
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap_2()
                        .p_3()
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(format_row)
                                .child(div().text_xs().text_color(palette.text_secondary).child(logic_hint)),
                        )
                        .child(tech_row.flex_shrink_0())
                        .when(!facets.genres.is_empty() || !facets.tags.is_empty(), |el| {
                            el.child(genre_row.flex_shrink_0())
                        })
                        .when(!decades.is_empty(), |el| el.child(hist.flex_shrink_0()))
                        .overflow_y_scrollbar()
                        .id("focus-body"),
                ),
        )
}

fn facet_chip(
    id: ElementId,
    label: String,
    state: Option<bool>,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let text = match state {
        Some(true) => format!("− {label}"),
        _ => label,
    };
    let (active, excluded) = match state {
        Some(false) => (true, false),
        Some(true) => (false, true),
        None => (false, false),
    };
    small_btn(id, text, active, excluded, palette, on_click)
}

fn small_btn(
    id: ElementId,
    label: impl Into<SharedString>,
    active: bool,
    excluded: bool,
    palette: Palette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_2()
        .py_1()
        .min_h(px(22.0))
        .rounded_sm()
        .cursor_pointer()
        .text_xs()
        .when(active, |el| {
            el.bg(palette.accent_primary).text_color(rgb(0xFFFFFF))
        })
        .when(excluded, |el| {
            el.bg(palette.error_bg).text_color(rgb(0xFFFFFF))
        })
        .when(!active && !excluded, |el| {
            el.bg(palette.bg_sidebar)
                .border_1()
                .border_color(palette.border_subtle)
                .text_color(palette.text_secondary)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, w, cx| on_click(w, cx))
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::focus_body_max_h;

    #[test]
    fn focus_body_height_clamps_to_safe_bounds() {
        assert_eq!(focus_body_max_h(300.0), 120.0);
        assert!((focus_body_max_h(560.0) - 196.0).abs() < 0.01);
        assert_eq!(focus_body_max_h(1440.0), 240.0);
    }
}
