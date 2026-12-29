use gpui_kit::{Pixels, Size};

pub const SIDEBAR_EXPANDED_W: f32 = 220.0;
pub const SIDEBAR_COLLAPSED_W: f32 = 56.0;
pub const SIDEBAR_AUTO_COLLAPSE_W: f32 = 1024.0;
pub const MIN_ALBUM_COLS: usize = 2;
pub const MAX_ALBUM_COLS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeClass {
    Compact,
    Medium,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLayout {
    pub cols: usize,
    pub card_w: f32,
    pub gap: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub sidebar_collapsed: bool,
    pub content_w: f32,
}

impl LayoutMetrics {
    pub fn from_dims(viewport_w: f32, viewport_h: f32, sidebar_override: Option<bool>) -> Self {
        let sidebar_collapsed = sidebar_override.unwrap_or(viewport_w < SIDEBAR_AUTO_COLLAPSE_W);
        let sidebar_w = if sidebar_collapsed {
            SIDEBAR_COLLAPSED_W
        } else {
            SIDEBAR_EXPANDED_W
        };
        let content_w = (viewport_w - sidebar_w).max(320.0);
        Self {
            viewport_w,
            viewport_h,
            sidebar_collapsed,
            content_w,
        }
    }

    pub fn from_viewport(viewport: Size<Pixels>, sidebar_override: Option<bool>) -> Self {
        Self::from_dims(
            f32::from(viewport.width),
            f32::from(viewport.height),
            sidebar_override,
        )
    }

    pub fn fullscreen(viewport_w: f32, viewport_h: f32) -> Self {
        Self {
            viewport_w,
            viewport_h,
            sidebar_collapsed: true,
            content_w: viewport_w.max(320.0),
        }
    }

    pub fn size_class(self) -> SizeClass {
        if self.content_w < 720.0 {
            SizeClass::Compact
        } else if self.content_w < 1040.0 {
            SizeClass::Medium
        } else {
            SizeClass::Wide
        }
    }

    pub fn is_compact(self) -> bool {
        self.size_class() == SizeClass::Compact
    }

    pub fn page_pad(self) -> f32 {
        if self.content_w < 720.0 { 16.0 } else { 24.0 }
    }

    pub fn hero_pad(self) -> f32 {
        if self.content_w < 720.0 { 20.0 } else { 32.0 }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn card_grid(
        self,
        pad_x: f32,
        gap: f32,
        target_w: f32,
        min_w: f32,
        max_w: f32,
        min_cols: usize,
        max_cols: usize,
    ) -> GridLayout {
        let usable_w = (self.content_w - 2.0 * pad_x - 8.0).max(min_w);
        let raw_cols = ((usable_w + gap) / (target_w + gap)).floor() as usize;
        let cols = raw_cols.clamp(min_cols, max_cols);
        let total_gaps = gap * (cols.saturating_sub(1) as f32);
        let card_w = ((usable_w - total_gaps) / cols as f32)
            .floor()
            .clamp(min_w, max_w);
        GridLayout { cols, card_w, gap }
    }

    pub fn album_grid_in(self, pad_x: f32) -> GridLayout {
        self.card_grid(pad_x, 12.0, 176.0, 136.0, 256.0, MIN_ALBUM_COLS, MAX_ALBUM_COLS)
    }

    pub fn album_grid(self) -> GridLayout {
        self.album_grid_in(self.page_pad())
    }

    pub fn artist_grid(self) -> GridLayout {
        self.card_grid(self.page_pad(), 12.0, 168.0, 132.0, 224.0, 2, 6)
    }

    pub fn genre_grid(self) -> GridLayout {
        self.card_grid(self.page_pad(), 12.0, 196.0, 156.0, 260.0, 2, 6)
    }

    pub fn popover_size(self, preferred_w: f32, preferred_h: f32) -> (f32, f32) {
        (
            (self.viewport_w - 32.0).clamp(260.0, preferred_w),
            (self.viewport_h - 130.0).clamp(240.0, preferred_h),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_grid_columns_cap_at_six_and_scale_down() {
        let cases = [
            (760.0, None, 3),
            (960.0, None, 4),
            (1024.0, None, 4),
            (1280.0, Some(false), 5),
            (1280.0, Some(true), 6),
            (1440.0, None, 6),
            (1920.0, None, 6),
            (2560.0, None, 6),
            (3840.0, None, 6),
        ];

        for (vw, ov, expected_cols) in cases {
            let m = LayoutMetrics::from_dims(vw, 800.0, ov);
            let g = m.album_grid();
            assert_eq!(
                g.cols, expected_cols,
                "viewport {vw} (override={ov:?}) got {} cols, expected {expected_cols}",
                g.cols
            );
            assert!(
                (MIN_ALBUM_COLS..=MAX_ALBUM_COLS).contains(&g.cols),
                "album cols out of bounds: {}",
                g.cols
            );
            let pad = m.page_pad();
            let row_w = g.cols as f32 * g.card_w + (g.cols - 1) as f32 * g.gap;
            assert!(
                row_w <= m.content_w - 2.0 * pad,
                "overflow at {vw}: row_w={row_w} > avail={}",
                m.content_w - 2.0 * pad
            );
        }
    }

    #[test]
    fn zero_horizontal_overflow_across_range() {
        let mut vw = 760.0;
        while vw <= 3840.0 {
            for ov in [None, Some(true), Some(false)] {
                let m = LayoutMetrics::from_dims(vw, 800.0, ov);
                let pad = m.page_pad();
                let g = m.album_grid();
                assert!(g.cols <= MAX_ALBUM_COLS);
                let row_w = g.cols as f32 * g.card_w + (g.cols - 1) as f32 * g.gap;
                assert!(
                    row_w <= m.content_w - 2.0 * pad,
                    "overflow at vw={vw} ov={ov:?}: row_w={row_w} avail={}",
                    m.content_w - 2.0 * pad
                );
            }
            vw += 20.0;
        }
    }

    #[test]
    fn sidebar_auto_collapses_and_respects_override() {
        assert!(LayoutMetrics::from_dims(800.0, 600.0, None).sidebar_collapsed);
        assert!(LayoutMetrics::from_dims(1023.0, 600.0, None).sidebar_collapsed);
        assert!(!LayoutMetrics::from_dims(1024.0, 600.0, None).sidebar_collapsed);
        assert!(!LayoutMetrics::from_dims(1280.0, 800.0, None).sidebar_collapsed);
        assert!(!LayoutMetrics::from_dims(800.0, 600.0, Some(false)).sidebar_collapsed);
        assert!(LayoutMetrics::from_dims(1600.0, 900.0, Some(true)).sidebar_collapsed);
    }

    #[test]
    fn popover_size_clamps_within_viewport() {
        let small = LayoutMetrics::from_dims(360.0, 400.0, None);
        assert_eq!(small.popover_size(380.0, 520.0), (328.0, 270.0));

        let tiny = LayoutMetrics::from_dims(250.0, 300.0, None);
        assert_eq!(tiny.popover_size(380.0, 520.0), (260.0, 240.0));

        let large = LayoutMetrics::from_dims(1440.0, 900.0, None);
        assert_eq!(large.popover_size(380.0, 520.0), (380.0, 520.0));
    }

    #[test]
    fn fullscreen_layout_uses_full_viewport_width() {
        let fs = LayoutMetrics::fullscreen(1280.0, 720.0);
        assert_eq!(fs.content_w, 1280.0);
        assert!(fs.sidebar_collapsed);
        assert_eq!(LayoutMetrics::fullscreen(200.0, 400.0).content_w, 320.0);
    }
}
