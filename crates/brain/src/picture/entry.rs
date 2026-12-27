use std::{ffi::OsStr, io, process::ExitCode};

use kumochi_protocol::constants::{SEAL_WORKER_ARG, SVG_WORKER_ARG};

use crate::platform;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Picture {
    Seal,
    Svg,
}

impl Picture {
    pub(crate) fn named(arg: &OsStr) -> Option<Self> {
        match arg.to_str()? {
            SEAL_WORKER_ARG => Some(Self::Seal),
            SVG_WORKER_ARG => Some(Self::Svg),
            _ => None,
        }
    }

    pub(crate) fn run(self) -> ExitCode {
        if let Err(status) = platform::admit_picture(self) {
            return status;
        }
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        let result = match self {
            Self::Seal => kumochi_attach_seal::worker::serve(&mut input, &mut output),
            Self::Svg => {
                let Some(fonts) = platform::picture_fonts() else {
                    return ExitCode::FAILURE;
                };
                kumochi_svg_draw::exchange::serve(&mut input, &mut output, &fonts)
            }
        };
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    }
}
