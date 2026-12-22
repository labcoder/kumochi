//! `kumochid --svg-worker`: draws one checked SVG for the shell that started it, in a job that
//! caps its memory and an `AppContainer` with no capabilities. It serves nothing outside that
//! container, reads no file but the listed fonts, and logs nothing, since its only input is the
//! model's drawing.

use std::io;
use std::path::PathBuf;

use kumochi_svg_draw::Fonts;

use crate::platform::Container;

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

/// Serves one drawing request on stdin and its reply on stdout.
///
/// # Errors
/// `PermissionDenied` outside a container with no capabilities; otherwise the request's or the
/// pipes' error.
pub fn serve() -> io::Result<()> {
    if !Container::holds_this_process() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    kumochi_svg_draw::exchange::serve(&mut io::stdin().lock(), &mut io::stdout().lock(), &fonts())
}

/// The listed faces this Windows has. Without Segoe UI there are none, and a drawing with text is
/// refused.
fn fonts() -> Fonts {
    let folder = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("Fonts"));
    let files = folder.into_iter().flat_map(|folder| {
        FONT_FILES
            .into_iter()
            .filter_map(move |file| std::fs::read(folder.join(file)).ok())
    });
    Fonts::new(files, "Segoe UI", "Consolas").unwrap_or_else(Fonts::none)
}
