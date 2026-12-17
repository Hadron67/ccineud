//! Drawing and text metrics of the widget tree.
//!
//! Both traits are implemented by the host. [`Painter`] exposes rectangle,
//! rounded rectangle, circle, line and left-aligned text primitives;
//! [`TextMetrics`] is the host's font measurement, used by widgets to centre or
//! right-align text without knowing the renderer's text vocabulary. A painter
//! measures too, so a widget can position text while it draws.

use ccineud_util::math::{Rect, Rgba, Vec2};

/// Size of a widget in logical pixels.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Size {
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

/// Colours and font size of the widget chrome.
///
/// The map and single-line views keep their own palettes; this theme only
/// covers the controls.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Theme {
    /// Default text colour.
    pub text: Rgba,
    /// Panel background.
    pub panel: Rgba,
    /// Accent colour of the selected or focused control.
    pub accent: Rgba,
    /// Font size in logical pixels.
    pub font_size: f32,
}

impl Default for Theme {
    /// Neutral dark control colours with a 14 px font.
    fn default() -> Theme {
        Theme {
            text: Rgba {
                r: 222,
                g: 222,
                b: 226,
                a: 255,
            },
            panel: Rgba {
                r: 30,
                g: 32,
                b: 36,
                a: 235,
            },
            accent: Rgba {
                r: 64,
                g: 132,
                b: 214,
                a: 255,
            },
            font_size: 14.0,
        }
    }
}

/// Immediate-mode drawing primitives of the widget tree.
///
/// The painter does not clip: a widget that draws outside its rectangle is
/// still drawn. Layout is expected to keep children inside their parent.
pub trait Painter: TextMetrics {
    /// Fills `rect` with `color`.
    fn rect(&mut self, rect: Rect, color: Rgba);

    /// Fills a rectangle whose corners are rounded by `radius`.
    ///
    /// The default implementation is a plain rectangle; renderers that can
    /// draw curves override it so controls keep their intended shape.
    fn round_rect(&mut self, rect: Rect, _radius: f32, color: Rgba) {
        self.rect(rect, color);
    }

    /// Fills a circle centred at `center`.
    ///
    /// The default implementation fills the bounding rectangle.
    fn circle(&mut self, center: Vec2<f32>, radius: f32, color: Rgba) {
        self.rect(
            Rect::from_corners(
                Vec2::new(center.x - radius, center.y - radius),
                Vec2::new(center.x + radius, center.y + radius),
            ),
            color,
        );
    }

    /// Draws one line from `from` to `to` with the given width in logical
    /// pixels.
    fn line(&mut self, from: Vec2<f32>, to: Vec2<f32>, width: f32, color: Rgba);

    /// Draws left-aligned `text` with its baseline anchored at `pos`.
    fn text(&mut self, pos: Vec2<f32>, text: &str, size: f32, color: Rgba);
}

/// Host-side font measurement.
pub trait TextMetrics {
    /// Size of `text` at `size` logical pixels.
    fn measure(&self, text: &str, size: f32) -> Size;
}
