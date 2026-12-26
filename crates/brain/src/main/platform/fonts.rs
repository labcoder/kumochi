use std::path::PathBuf;

use kumochi_svg_draw::Fonts;

/// The font files the worker reads, all part of Windows: Segoe UI, and Consolas for `monospace`,
/// each regular, bold, italic and both.
const FONT_FILES: [&str; 8] = [
    "segoeui.ttf",
    "segoeuib.ttf",
    "segoeuii.ttf",
    "segoeuiz.ttf",
    "consola.ttf",
    "consolab.ttf",
    "consolai.ttf",
    "consolaz.ttf",
];

/// The listed faces this Windows has. Without Segoe UI there are none, and a drawing with text is
/// refused.
#[expect(
    clippy::unnecessary_wraps,
    reason = "Mac can refuse missing fonts; Windows still draws shapes"
)]
pub(crate) fn picture_fonts() -> Option<Fonts> {
    let folder = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("Fonts"));
    let files = folder.into_iter().flat_map(|folder| {
        FONT_FILES
            .into_iter()
            .filter_map(move |file| std::fs::read(folder.join(file)).ok())
    });
    Some(Fonts::new(files, "Segoe UI", "Consolas").unwrap_or_else(Fonts::none))
}
