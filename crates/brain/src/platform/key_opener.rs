use kumochi_protocol::key_submission::BODY_LEN;

use super::ShellOwner;

#[derive(Debug)]
pub(crate) enum KeyOpener {
    #[cfg(windows)]
    Windows(kumochi_process::SameLogon),
    #[cfg(unix)]
    Mac(super::unix::pair::Submission),
    #[cfg(test)]
    Plain,
    #[cfg(test)]
    Refusing,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenError {
    #[cfg_attr(
        not(any(windows, unix, test)),
        expect(dead_code, reason = "no opener on this platform")
    )]
    #[error("the key frame didn't open")]
    Refused,
}

impl KeyOpener {
    pub(crate) fn admit(peer: &ShellOwner) -> Option<Self> {
        #[cfg(windows)]
        return peer.same_logon().map(Self::Windows);
        #[cfg(not(windows))]
        {
            let _ = peer;
            None
        }
    }

    pub(crate) fn open(&self, body: &mut [u8; BODY_LEN]) -> Result<(), OpenError> {
        let _ = body;
        match *self {
            #[cfg(windows)]
            Self::Windows(proof) => proof.open(body).map_err(|_| OpenError::Refused),
            #[cfg(unix)]
            Self::Mac(ref submission) => {
                if submission.live() {
                    Ok(())
                } else {
                    zeroize::Zeroize::zeroize(body);
                    Err(OpenError::Refused)
                }
            }
            #[cfg(test)]
            Self::Plain => Ok(()),
            #[cfg(test)]
            Self::Refusing => Err(OpenError::Refused),
        }
    }
}
