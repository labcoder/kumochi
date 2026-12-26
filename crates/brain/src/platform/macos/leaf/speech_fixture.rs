use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use kumochi_protocol::constants::{BRAIN_HELPER, ProductIdentity};
use kumochi_protocol::voice::mac_arm64::{ORT, RECORD_BYTES, SHERPA, SignedFile, SignedLibraries};
use kumochi_storage::{Seal, check_named, open_sealed};

use super::{Seat, parent_code};
use crate::platform::library::{check_pin, hex};

mod signing;
#[cfg(test)]
mod tests;

impl Seat {
    pub(in crate::platform::macos) fn authenticate_speech(&self) -> bool {
        if !cfg!(target_arch = "aarch64") || !objc2::available!(macos = 14.0) {
            return false;
        }
        let Ok(image) = std::env::current_exe() else {
            return false;
        };
        authenticate(&image, |app| {
            let parent = parent_code::guest(&self.parent)?;
            signing::validate(&parent, app)
        })
        .is_some()
    }
}

fn authenticate(image: &Path, validate: impl FnOnce(&Path) -> Option<()>) -> Option<()> {
    let shell = format!("{}.app", ProductIdentity::DEV.display_name);
    let relative = Path::new(&shell).join("Contents").join(BRAIN_HELPER);
    if !image.is_absolute() || !image.ends_with(&relative) {
        return None;
    }
    let out = image.ancestors().nth(relative.components().count())?;
    let anchor = out.parent()?;
    let contents = image.parent()?.parent()?;
    let frameworks = contents.join("Frameworks");
    let record = contents.join("Resources/speech-libraries.bin");
    let ort = frameworks.join(ORT.name);
    let sherpa = frameworks.join(SHERPA.name);

    let mut resource = open_sealed(anchor, &record, Seal::ReadOnly).ok()?;
    let mut first = open_sealed(anchor, &ort, Seal::ReadExecute).ok()?;
    let mut second = open_sealed(anchor, &sherpa, Seal::ReadExecute).ok()?;

    validate(contents.parent()?)?;
    let mut bytes = [0; RECORD_BYTES];
    resource.read_exact(&mut bytes).ok()?;
    if resource.read(&mut [0]).ok()? != 0 {
        return None;
    }
    let pins = SignedLibraries::decode(&bytes)?;
    check(&mut first, pins.ort)?;
    check(&mut second, pins.sherpa)?;
    check_named(anchor, &resource, &record).ok()?;
    check_named(anchor, &first, &ort).ok()?;
    check_named(anchor, &second, &sherpa).ok()
}

fn check(file: &mut File, pin: SignedFile) -> Option<()> {
    check_pin(file, pin.bytes.get(), &hex(&pin.sha256), None).ok()
}
