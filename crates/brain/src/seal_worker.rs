//! `kumochid --seal-worker`: seals one image the user picked, for the shell that started it, in
//! a job that caps its memory and an `AppContainer` with no capabilities. It decodes untrusted
//! bytes, so it serves nothing outside that container; it logs nothing, since its only input is
//! the image.

use std::io;

use crate::platform::Container;

/// Serves one seal request on stdin and its reply on stdout.
///
/// # Errors
/// `PermissionDenied` outside a container with no capabilities; otherwise the request's or the
/// pipes' error.
pub fn serve() -> io::Result<()> {
    if !Container::holds_this_process() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    kumochi_attach_seal::worker::serve(&mut io::stdin().lock(), &mut io::stdout().lock())
}
