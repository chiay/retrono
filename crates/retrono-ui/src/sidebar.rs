use crate::{icons::{icon, route_icon}, theme::Palette};
use gpui_kit::{component::scroll::ScrollableElement as _, prelude::FluentBuilder, *};
use retrono_core::Route;

const LIBRARY_ROUTES: &[Route] = &[
    Route::Albums,
    Route::Tracks,
    Route::Artists,
    Route::Composers,
    Route::Compositions,
    Route::Genres,
    Route::Folders,
];

const MY_STUFF_ROUTES: &[Route] = &[
    Route::Playlists,
    Route::ListenLater,
    Route::Tags,
    Route::History,
];

const BROWSE_ROUTES: &[Route] = &[Route::LiveRadio];

pub fn render_sidebar(
    active: Route,
    collapsed: bool,
    palette: Palette,
    on_select: impl Fn(Route, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let width = if collapsed { px(56.0) } else { px(220.0) };

    div()
        .flex()
        .flex_col()
        .w(width)
        .h_full()
        .flex_shrink_0()
        .bg(palette.bg_sidebar)
        .border_r_1()
        .border_color(palette.border_subtle)
        .py_3()
        .px_2()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_1()
                .child(nav_item(Route::Home, active, collapsed, palette, on_select.clone()))
                .child(section_group("MY LIBRARY", LIBRARY_ROUTES, active, collapsed, palette, on_select.clone()))
                .child(section_group("MY STUFF", MY_STUFF_ROUTES, active, collapsed, palette, on_select.clone()))
                .child(section_group("BROWSE", BROWSE_ROUTES, active, collapsed, palette, on_select.clone()))
                .overflow_y_scrollbar()
                .id("sidebar-nav"),
        )
        .child(
            div()
                .flex_shrink_0()
                .pt_2()
                .border_t_1()
                .border_color(palette.border_subtle)
                .flex()
                .flex_col()
                .gap_0p5()
                .child(nav_item(Route::Dsp, active, collapsed, palette, on_select.clone()))
                .child(nav_item(Route::Settings, active, collapsed, palette, on_select)),
        )
}

fn section_group(
    title: &'static str,
    routes: &'static [Route],
    active: Route,
    collapsed: bool,
    palette: Palette,
    on_select: impl Fn(Route, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let mut group = div()
        .flex()
        .flex_shrink_0()
        .flex_col()
        .gap_0p5()
        .when(collapsed, |el| el.mt_1())
        .when(!collapsed, |el| el.mt_3());
    if !collapsed {
        group = group.child(
            div()
                .flex_shrink_0()
                .px_2()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child(title),
        );
    }
    for &route in routes {
        group = group.child(nav_item(route, active, collapsed, palette, on_select.clone()));
    }
    group
}

fn nav_item(
    route: Route,
    active: Route,
    collapsed: bool,
    palette: Palette,
    on_select: impl Fn(Route, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let is_active = route == active;
    let color = if is_active {
        palette.accent_text
    } else {
        palette.text_secondary
    };

    div()
        .id(("nav", route.nav_index()))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_start()
        .gap_2p5()
        .h(px(if collapsed { 26.0 } else { 30.0 }))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .when(collapsed, |el| {
            el.justify_center()
                .px_0()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(route.label()).build(window, cx)
                })
        })
        .when(is_active, |el| {
            el.bg(palette.bg_hover)
                .text_color(palette.accent_text)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!is_active, |el| {
            el.text_color(palette.text_primary)
                .hover(|s| s.bg(palette.bg_hover))
        })
        .on_click(move |_, window, cx| on_select(route, window, cx))
        .child(icon(route_icon(route), 15.0, color))
        .when(!collapsed, |el| el.child(route.label()))
}
