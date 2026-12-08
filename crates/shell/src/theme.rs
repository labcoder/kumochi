//! Product palette overrides retained across global appearance changes.

use std::rc::Rc;

use gpui_kit::App;
use gpui_kit::component::Theme;
use kumochi_shell_core::button::{DAY, DUSK};

/// Installs the shell palette after `gpui_kit::init`, preserving the current mode.
pub fn init(cx: &mut App) {
    Theme::update(cx, |theme| {
        let light = &mut Rc::make_mut(&mut theme.light_theme).colors;
        light.danger = Some("#B91C1C".into());
        light.link = Some("#1D4ED8".into());
        light.link_hover = Some("#1E40AF".into());
        light.link_active = Some("#1E3A8A".into());
        light.ring = Some(format!("#{:08X}", DAY.ring.0).into());

        let dark = &mut Rc::make_mut(&mut theme.dark_theme).colors;
        dark.link = Some("#93C5FD".into());
        dark.link_hover = Some("#BFDBFE".into());
        dark.link_active = Some("#DBEAFE".into());
        dark.ring = Some(format!("#{:08X}", DUSK.ring.0).into());
    });
    Theme::change(Theme::global(cx).mode, None, cx);
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::theme::ThemeMode;
    use gpui_kit::{TestAppContext, rgb};

    use super::*;

    #[gpui::test]
    fn palette_survives_global_mode_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let dark = Theme::global(cx).colors;
            init(cx);
            assert_eq!(Theme::global(cx).mode, ThemeMode::Dark);
            for _ in 0..2 {
                Theme::change(ThemeMode::Light, None, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.danger, rgb(0xB9_1C_1C).into());
                assert_eq!(theme.link, rgb(0x1D_4E_D8).into());
                assert_eq!(theme.ring, rgb(0x4F_48_C9).into());
                Theme::change(ThemeMode::Dark, None, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.danger, dark.danger);
                assert_eq!(theme.link, rgb(0x93_C5_FD).into());
                assert_eq!(theme.ring, rgb(0xB8_B2_F7).into());
            }
        });
    }
}
