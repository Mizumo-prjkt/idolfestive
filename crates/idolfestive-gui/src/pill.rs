use gpui_kit::App;
use gpui_kit::component::{ColorName, Theme, ThemeConfig, tag::Tag};
use std::rc::Rc;

/// Theme-adaptive status pill constructors for light and dark mode.
///
/// Upstream `Tag::success`/`warning`/`danger`/`info` render bright solid fills
/// with low-contrast foregrounds in dark mode. `Tag::color(...)` adapts cleanly:
/// soft pastel fills with dark saturated text in light mode, and deep
/// translucent fills with bright pastel text in dark mode.
pub struct Pill;

impl Pill {
    pub fn primary() -> Tag {
        Tag::color(ColorName::Blue)
    }

    pub fn secondary() -> Tag {
        Tag::secondary()
    }

    pub fn success() -> Tag {
        Tag::color(ColorName::Green)
    }

    pub fn warning() -> Tag {
        Tag::color(ColorName::Amber)
    }

    pub fn danger() -> Tag {
        Tag::color(ColorName::Red)
    }

    pub fn info() -> Tag {
        Tag::color(ColorName::Sky)
    }
}

/// Repairs low-contrast `*_foreground` semantic colors in the bundled default dark theme.
pub fn apply_dark_theme_fixes(cx: &mut App) {
    Theme::update(cx, |theme| {
        let dark: &mut ThemeConfig = Rc::make_mut(&mut theme.dark_theme);
        dark.colors.success_foreground = Some("#052e16".into());
        dark.colors.warning_foreground = Some("#422006".into());
        dark.colors.danger_foreground = Some("#450a0a".into());
        dark.colors.info_foreground = Some("#083344".into());
    });
}
