mod device_picker;
mod format_badge;
mod icons;
mod layout;
mod media_controls;
mod playbar;
mod queue_panel;
mod shell;
mod sidebar;
mod signal_path;
mod theme;
mod views;
mod waveform;

use gpui_kit::{component::TitleBar, *};
use retrono_server::CoreHandle;
use shell::ShellView;

pub fn run(core: CoreHandle) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.0), px(800.0)),
                    cx,
                ))),
                window_min_size: Some(size(px(760.0), px(560.0))),
                ..TitleBar::window_options()
            };

            let core = core.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ShellView::new(core, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
