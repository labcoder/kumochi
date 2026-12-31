//! Kumochi's theme: the theme file, the tokens it adds to `NativeShell`'s own and the look a person
//! picks. `NativeShell`'s own tokens (`background`, `primary`, `radius`, ...) need no name here:
//! code reads them as fields of `nsh_base::theme()`.

use kumochi_protocol::message::AppearanceSettings;
pub(crate) use kumochi_protocol::message::{Backdrop, Look};
use nsh_base::{Input, Theme, ThemeError, input, theme};
use nsh_core::element::{
    IntoReactive, Memo, Signal, Styled, Tokens, color, computed, set_color_scheme, signal,
};
use nsh_core::platform::Appearance;

use crate::platform::{Os, Scheme as _};

/// The theme file, in shadcn's `cssVars` form: Dusk is its `dark` set and Day its `light` set.
const THEME: &str = include_str!("../../theme.json");

/// One appearance for the application surface and all windows it opens.
#[derive(Clone, Copy)]
pub(crate) struct LiveAppearance {
    pub(crate) saved: Signal<AppearanceSettings>,
    pub(crate) drawable: Signal<Backdrop>,
}

impl LiveAppearance {
    pub(crate) fn new() -> Self {
        Self {
            saved: signal(AppearanceSettings::default()),
            drawable: signal(Backdrop::Solid),
        }
    }

    pub(crate) fn apply(self, saved: AppearanceSettings, fixture: Option<Look>) {
        let previous = self.saved.get_untracked();
        if previous != saved {
            self.saved.set(saved);
        }
        if previous.look != saved.look && fixture.is_none() {
            set_color_scheme(appearance(saved.look));
        }
    }
}

/// The theme file's tokens over `NativeShell`'s defaults; an error when the file isn't JSON.
pub(crate) fn tokens() -> Result<Tokens, ThemeError> {
    // What it reports leaving out is empty: the file is compiled in and a test checks that.
    Theme::from_json_lenient(THEME).map(|(theme, _left_out)| theme.into_tokens())
}

pub(crate) fn text_input() -> Input {
    let field = input()
        .text_color(|| theme().foreground)
        .caret_color(|| color(theme().foreground))
        // Unset, Windows paints a placeholder at half the ink, under 4.5:1 on glass and on `secondary`; three quarters holds it.
        .placeholder_color(|| color(theme().foreground.opacity(0.75)));
    if !Os::THEMED_SELECTION {
        return field;
    }
    // Unset, Windows tints a selection for dark ink in either look; a contrast theme's own still wins.
    // One step under opaque: NativeShell draws a fully opaque selection as a 30% tint.
    field.selection_color(|| color(theme().selection()).opacity(254.0 / 255.0))
}

/// The system's password field, which tells Kumo only whether it holds focus. Shown or `hidden`,
/// it's a password to the system: never spell-checked, corrected, capitalized or suggested.
pub(crate) fn secret_input(hidden: impl IntoReactive<bool>) -> Input {
    super::attention::private_field(
        text_input()
            .masked(hidden)
            .auto_fill(nsh_core::AutoFill::Password)
            .auto_correct(false)
            .auto_capitalize(nsh_core::AutoCapitalize::None),
    )
}

/// Declares `$name`, one variant per token, with `ALL` and each one's name in the theme file.
macro_rules! token_names {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $token:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum $name {
            $($variant,)*
        }

        impl $name {
            /// Every one.
            pub(crate) const ALL: &[Self] = &[$(Self::$variant),*];

            /// Its name in the theme file.
            pub(crate) const fn token(self) -> &'static str {
                match self {
                    $(Self::$variant => $token,)*
                }
            }
        }
    };
}

token_names! {
    /// A colour the theme adds to `NativeShell`'s, named for its role.
    Tone {
        SubtleForeground = "subtle-foreground",
        Selection = "selection",
        Bubble = "bubble",
        BubbleForeground = "bubble-foreground",
        Code = "code",
        Attention = "attention",
        AttentionForeground = "attention-foreground",
        Info = "info",
        Success = "success",
        Glass = "glass",
        GlassThin = "glass-thin",
        Mark = "mark",
        MarkEdge = "mark-edge",
        MarkForeground = "mark-foreground",
        MarkMarker = "mark-marker",
        MarkDim = "mark-dim",
        LightListen = "light-listen",
        LightSpeak = "light-speak",
        LightAttention = "light-attention",
        BarAttentionRing = "bar-attention-ring",
        LightError = "light-error",
        PointerLine = "pointer-line",
        PointerLineEdge = "pointer-line-edge",
        PreviewDuskSky = "preview-dusk-sky",
        PreviewDuskSkyMid = "preview-dusk-sky-mid",
        PreviewDuskSkyLow = "preview-dusk-sky-low",
        PreviewDuskGlow = "preview-dusk-glow",
        PreviewDaySky = "preview-day-sky",
        PreviewDaySkyMid = "preview-day-sky-mid",
        PreviewDaySkyLow = "preview-day-sky-low",
        PreviewDayGlow = "preview-day-glow",
        PreviewBehind = "preview-behind",
        PreviewBehindEnd = "preview-behind-end",
        PreviewStripe = "preview-stripe",
        PreviewStripeAlt = "preview-stripe-alt",
    }
}

token_names! {
    /// A length the theme adds to `NativeShell`'s `radius`, in points, named for its role.
    Size {
        RadiusSm = "radius-sm",
        RadiusCard = "radius-card",
        RadiusPopover = "radius-popover",
        RadiusBox = "radius-box",
        RadiusBubbleTail = "radius-bubble-tail",
        RadiusPanel = "radius-panel",
        RadiusWindow = "radius-window",
        BarWidth = "size-bar-width",
        BarHeight = "size-bar-height",
        BarInset = "size-bar-inset",
        PeekWidth = "size-peek-width",
        PeekHeight = "size-peek-height",
        KumoPeek = "size-kumo-peek",
        KumoPerch = "size-kumo-perch",
        KumoCarried = "size-kumo-carried",
        PanelWidth = "size-panel-width",
        PanelHeight = "size-panel-height",
        PanelInset = "size-panel-inset",
        WindowWidth = "size-window-width",
        WindowHeight = "size-window-height",
        WindowMinWidth = "size-window-min-width",
        WindowMinHeight = "size-window-min-height",
        Header = "size-header",
        SidebarSettings = "size-sidebar-settings",
        SidebarSettingsWindow = "size-sidebar-settings-window",
        SidebarTasks = "size-sidebar-tasks",
        OnboardingWidth = "size-onboarding-width",
        GapCard = "gap-card",
        GapGroupHeader = "gap-group-header",
        GapGroup = "gap-group",
        PadPanel = "pad-panel",
        PadWindow = "pad-window",
        TextDisplay = "text-display",
        LeadingDisplay = "leading-display",
        TextHeading = "text-heading",
        LeadingHeading = "leading-heading",
        TextTitle = "text-title",
        LeadingTitle = "leading-title",
        TextBody = "text-body",
        LeadingBody = "leading-body",
        TextCaption = "text-caption",
        LeadingCaption = "leading-caption",
        TextKeycap = "text-keycap",
        LeadingKeycap = "leading-keycap",
        TextCode = "text-code",
        LeadingCode = "leading-code",
    }
}

/// The appearance `NativeShell` shows this palette in.
pub(crate) const fn appearance(look: Look) -> Appearance {
    match look {
        Look::MatchSystem => Appearance::System,
        Look::Dusk => Appearance::Dark,
        Look::Day => Appearance::Light,
    }
}

/// How much of the system a backdrop needs: Solid none, Blurred a blur, Glass the system's glass.
const fn needs(backdrop: Backdrop) -> u8 {
    match backdrop {
        Backdrop::Solid => 0,
        Backdrop::Blurred => 1,
        Backdrop::Glass => 2,
    }
}

/// Whether a system that draws up to `drawable` can draw `backdrop`.
pub(crate) const fn draws(drawable: Backdrop, backdrop: Backdrop) -> bool {
    needs(backdrop) <= needs(drawable)
}

/// What the ground requests: `requested`, lowered to the richest `drawable` allows.
/// `NativeShell` can still fail to make the material.
pub(crate) const fn effective(requested: Backdrop, drawable: Backdrop) -> Backdrop {
    if draws(drawable, requested) {
        requested
    } else {
        drawable
    }
}

/// The ground the peek and the panel draw: `requested` within `drawable`, following both.
pub(crate) fn backdrop(
    requested: impl Fn() -> Backdrop + 'static,
    drawable: Signal<Backdrop>,
) -> Memo<Backdrop> {
    computed(move || effective(requested(), drawable.get()))
}

/// The theme's number for `size`, or `fallback` while the theme file lacks it.
pub(crate) fn length(size: Size, fallback: f32) -> f32 {
    theme().number(size.token()).unwrap_or(fallback)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;

    use nsh_core::color::{Rgba, black, white};
    use nsh_core::element::{
        AdaptiveColor, Component, Environment, FONT_MONO, FONT_SANS, IntoElement, NoEvent,
        ParentElement, Root, Scope, view,
    };
    use nsh_core::platform::Idiom;
    use nsh_core::{ApproxTextEngine, Color, Core, JsonValue, MountItem, Points};

    use super::*;

    /// `color` as 8-bit RGBA, Day then Dusk: the pin keeps f32 HSLA and packs it to bytes.
    fn rgba(color: AdaptiveColor) -> (u32, u32) {
        (Color::from(color.light).0, Color::from(color.dark).0)
    }

    /// The names in section `section` of the theme file, as written, each with text for a value:
    /// the reader takes a null as unset without saying so, and Day's value then shows in Dusk.
    fn names(section: &str) -> BTreeSet<String> {
        let file: JsonValue = THEME.parse().expect("the theme file is JSON");
        let fields = file["cssVars"][section]
            .as_object()
            .expect("each section is an object");
        let unwritten: Vec<&String> = fields
            .iter()
            .filter(|(_, value)| !value.is_string())
            .map(|(name, _)| name)
            .collect();
        assert_eq!(unwritten, Vec::<&String>::new(), "{section}: not text");
        fields.keys().cloned().collect()
    }

    #[test]
    fn the_theme_file_reads_with_nothing_left_out() {
        let (_, left_out) = Theme::from_json_lenient(THEME).expect("the theme file is JSON");
        assert_eq!(left_out, Vec::<String>::new());
        for section in ["theme", "dark", "light"] {
            assert!(!names(section).is_empty(), "{section} is empty");
        }
    }

    #[test]
    fn the_pin_reads_each_form_as_the_spec_means_it() {
        let tokens = tokens().expect("the theme file is JSON");
        let color = |name: &str| rgba(tokens.color(name).expect(name));
        assert_eq!(color("attention"), (0x9B42_1DFF, 0xFFC2_A6FF), "a hex");
        assert_eq!(color("bar-attention-ring"), (0xE887_5AFF, 0), "Day only");
        // 86% of 255 is 219.3, which the pin's byte rounds to 219 (0xDB); 80% is 204 (0xCC).
        assert_eq!(
            color("glass"),
            (0xFAF9_FFDB, 0x1212_18CC),
            "a colour with alpha"
        );
        assert_eq!(color("foreground"), (0x1B1A_2BFF, 0xF5F3_FFFF), "a hex");
        assert_eq!(
            tokens.color("bubble-foreground"),
            tokens.color("foreground"),
            "a var"
        );
        assert_eq!(
            color("pointer-line"),
            (0xFF14_93FF, 0xFF14_93FF),
            "both looks"
        );
        assert_eq!(tokens.number("radius-panel"), Some(22.0), "a length");
        assert_eq!(tokens.number("text-body"), Some(14.0), "a length");
        assert_eq!(tokens.number("leading-body"), Some(20.0), "a length");
        assert_eq!(
            tokens.number("radius"),
            Some(9.0),
            "NativeShell's own radius"
        );
    }

    #[test]
    fn the_code_and_the_file_name_the_same_tokens() {
        let pin = Theme::default();
        let own: BTreeSet<&str> = pin
            .tokens()
            .colors()
            .map(|(name, _)| name)
            .chain(pin.tokens().numbers().map(|(name, _)| name))
            .chain([FONT_SANS, FONT_MONO])
            .collect();
        let ours: BTreeSet<&str> = Tone::ALL
            .iter()
            .map(|tone| tone.token())
            .chain(Size::ALL.iter().map(|size| size.token()))
            .collect();
        assert_eq!(ours.len(), Tone::ALL.len() + Size::ALL.len(), "named once");
        assert!(
            own.is_disjoint(&ours),
            "NativeShell's own tokens get no name"
        );
        let tokens = tokens().expect("the theme file is JSON");
        let unset: Vec<&str> = Tone::ALL
            .iter()
            .map(|tone| tone.token())
            .filter(|name| tokens.color(name).is_none())
            .chain(
                Size::ALL
                    .iter()
                    .map(|size| size.token())
                    .filter(|name| tokens.number(name).is_none()),
            )
            .collect();
        assert_eq!(unset, Vec::<&str>::new(), "a Tone or a Size the file lacks");
        let unknown: Vec<String> = ["theme", "dark", "light"]
            .into_iter()
            .flat_map(names)
            .filter(|name| !own.contains(name.as_str()) && !ours.contains(name.as_str()))
            .collect();
        assert_eq!(unknown, Vec::<String>::new(), "a name the code lacks");
    }

    /// WCAG's contrast ratio of two opaque colours.
    pub(crate) fn contrast(a: Rgba, b: Rgba) -> f32 {
        let lum = |c: Rgba| {
            let ch = |v: f32| {
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    pub(crate) fn assert_card_text(
        core: &nsh_core::Core<crate::platform::TextEngine>,
        items: &[MountItem],
        look: Look,
        label: &str,
        selected_pill: Option<Color>,
    ) -> (nsh_core::NodeId, nsh_core::ResolvedTextStyle) {
        let (node, text_style) = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == label => {
                    Some((*id, text.spans[0].style))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        let mut ink = Rgba::from(text_style.color);
        let mut path = Vec::new();
        core.key_path(node, &mut path);
        let mut fills = Vec::new();
        for node in path.into_iter().rev() {
            if let Some(style) = items.iter().rev().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == node => Some(style),
                _ => None,
            }) {
                ink = ink.opacity(style.opacity);
                if style.background_color.0 & 0xff != 0 {
                    fills.push(Rgba::from(style.background_color));
                }
            }
        }
        assert!(!fills.is_empty(), "{label} has a card or tab track");
        fills.extend(selected_pill.map(Rgba::from));
        let color = |name: &str| {
            let token = core.tokens().color(name).expect(name);
            Rgba::from(if look == Look::Day {
                token.light
            } else {
                token.dark
            })
        };
        let desktop = if look == Look::Day { black() } else { white() };
        // Glass's material picks its own light or dark base, so its worst case is near the bare
        // desktop's, as Blurred's is.
        let blurred = Rgba::from(desktop).blend(color("glass"));
        let glass = Rgba::from(desktop).blend(color(Tone::GlassThin.token()));
        for ground in [color("background"), blurred, glass] {
            let surface = fills.iter().fold(ground, |base, fill| base.blend(*fill));
            let ratio = contrast(surface.blend(ink), surface);
            assert!(
                ratio >= 4.5,
                "{look:?}: {label} on {surface:?} is {ratio}:1"
            );
            if selected_pill.is_some() {
                assert_eq!(
                    ink.to_packed(),
                    color("foreground").to_packed(),
                    "selected {label}"
                );
            } else {
                assert!(
                    ratio < contrast(color("foreground"), surface),
                    "{label} stays secondary"
                );
            }
        }
        (node, text_style)
    }

    #[test]
    fn inline_code_reads_as_a_chip_with_readable_text_in_both_looks() {
        let tokens = tokens().expect("the theme file is JSON");
        let color = |name: &str| tokens.color(name).expect(name);
        let (solid, glass, thin, code, text) = (
            color("background"),
            color("glass"),
            color(Tone::GlassThin.token()),
            color(Tone::Code.token()),
            color("foreground"),
        );
        let (black, white) = (
            Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            Rgba {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        );
        for (look, solid, glass, thin, code, text) in [
            (
                "Day",
                solid.light,
                glass.light,
                thin.light,
                code.light,
                text.light,
            ),
            (
                "Dusk", solid.dark, glass.dark, thin.dark, code.dark, text.dark,
            ),
        ] {
            // The solid ground, and Blurred's and Glass's over the darkest and the lightest desktop.
            let (glass, thin) = (Rgba::from(glass), Rgba::from(thin));
            for ground in [
                Rgba::from(solid),
                black.blend(glass),
                white.blend(glass),
                black.blend(thin),
                white.blend(thin),
            ] {
                let chip = ground.blend(Rgba::from(code));
                // The pin's own faint tint, which the owner couldn't see, reached 1.29.
                assert!(
                    contrast(chip, ground) >= 1.35,
                    "{look}: the chip shows on {ground:?}"
                );
                assert!(
                    contrast(Rgba::from(text), chip) >= 4.5,
                    "{look}: its words read on {ground:?}"
                );
            }
        }
    }

    struct EmptyField;

    impl Component for EmptyField {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view().child(text_input().placeholder("Search"))
        }
    }

    /// An empty field as the backend gets it in `look`, the look's colours by name, and the
    /// grounds a window can put behind it.
    fn empty_field(
        look: Look,
    ) -> (
        nsh_core::InputConfig,
        impl Fn(&str) -> Rgba,
        [(&'static str, Rgba); 5],
    ) {
        let mut core = Core::new(
            ApproxTextEngine,
            nsh_core::Size::new(Points(240.0), Points(40.0)),
        );
        core.set_environment(Environment {
            idiom: Idiom::Desktop,
            ..Environment::default()
        });
        core.set_tokens(tokens().expect("the theme file is JSON"));
        core.set_appearance(appearance(look));
        core.mount_root(&Root::new::<EmptyField>(|| ()));
        let config = core
            .commit()
            .expect("the field mounted")
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { config, .. } => Some(config.as_ref().clone()),
                _ => None,
            })
            .expect("the field");
        let color = move |name: &str| {
            let token = core.tokens().color(name).expect(name);
            Rgba::from(if look == Look::Day {
                token.light
            } else {
                token.dark
            })
        };
        let (glass, thin) = (color("glass"), color(Tone::GlassThin.token()));
        let grounds = [
            ("solid", color("background")),
            ("glass over black", Rgba::from(black()).blend(glass)),
            ("glass over white", Rgba::from(white()).blend(glass)),
            ("glass-thin over black", Rgba::from(black()).blend(thin)),
            ("glass-thin over white", Rgba::from(white()).blend(thin)),
        ];
        (config, color, grounds)
    }

    #[test]
    fn an_empty_text_input_reads_on_the_grounds_of_the_tasks_and_model_searches() {
        for look in [Look::Day, Look::Dusk] {
            let (config, color, grounds) = empty_field(look);
            // Windows and macOS paint an unset placeholder at half the ink.
            let ink = Rgba::from(
                config
                    .placeholder_color
                    .unwrap_or(config.style.color.with_alpha(0.5)),
            );
            for (ground, base) in grounds {
                // The Tasks search fills `secondary` over the panel; the model search sits on `popover`.
                for (search, surface) in [
                    ("Tasks", base.blend(color("secondary"))),
                    ("Models", base.blend(color("popover"))),
                ] {
                    let ratio = contrast(surface.blend(ink), surface);
                    assert!(
                        ratio >= 4.5,
                        "{look:?}: the {search} placeholder on {ground} is {ratio}:1"
                    );
                    assert!(
                        ratio < contrast(color("foreground"), surface),
                        "{look:?}: the {search} placeholder on {ground} stays secondary"
                    );
                }
            }
        }
    }

    #[test]
    fn selected_text_reads_and_its_selection_shows_in_every_field_of_both_looks() {
        for look in [Look::Day, Look::Dusk] {
            let (config, color, grounds) = empty_field(look);
            if !Os::THEMED_SELECTION {
                assert_eq!(config.selection_color, None, "{look:?}: the system's own");
                continue;
            }
            let fill = config
                .selection_color
                .expect("a field paints the theme's selection");
            assert_eq!(
                fill.0 & 0xff,
                0xfe,
                "{look:?}: as solid as NativeShell draws as written"
            );
            let fill = Rgba::from(fill);
            let text = contrast(Rgba::from(config.style.color), fill);
            assert!(text >= 4.5, "{look:?}: selected text is {text}:1");
            let (card, secondary) = (color("card"), color("secondary"));
            for (ground, base) in grounds {
                // Over white through glass, ink at 4.5 leaves a Dusk card's reply field 1.33 at most.
                let floor = if ground == "solid" { 2.3 } else { 1.29 };
                for (field, surface) in [
                    ("bare", base),
                    ("the message box", base.blend(card)),
                    ("the Tasks search", base.blend(secondary)),
                    ("a task card's reply", base.blend(card).blend(secondary)),
                    ("the model search", base.blend(color("popover"))),
                ] {
                    let ratio = contrast(fill, surface);
                    assert!(
                        ratio >= floor,
                        "{look:?}: a selection in {field} on {ground} is {ratio}:1"
                    );
                }
            }
        }
    }

    #[test]
    fn dusk_and_day_define_the_same_names() {
        assert_eq!(names("dark"), names("light"));
    }

    #[test]
    fn each_look_shows_in_its_appearance() {
        assert_eq!(Look::default(), Look::MatchSystem);
        assert_eq!(appearance(Look::MatchSystem), Appearance::System);
        assert_eq!(appearance(Look::Dusk), Appearance::Dark);
        assert_eq!(appearance(Look::Day), Appearance::Light);
    }

    #[test]
    fn a_choice_is_lowered_to_what_the_system_draws() {
        assert_eq!(Backdrop::default(), Backdrop::Glass);
        let (glass, blurred, solid) = (Backdrop::Glass, Backdrop::Blurred, Backdrop::Solid);
        for (choice, drawable, asked) in [
            (glass, glass, glass),
            (glass, blurred, blurred),
            (glass, solid, solid),
            (blurred, glass, blurred),
            (blurred, blurred, blurred),
            (blurred, solid, solid),
            (solid, glass, solid),
            (solid, blurred, solid),
            (solid, solid, solid),
        ] {
            assert_eq!(
                effective(choice, drawable),
                asked,
                "{choice:?} within {drawable:?}"
            );
        }
    }
}
