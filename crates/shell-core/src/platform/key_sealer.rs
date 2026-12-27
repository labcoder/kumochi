use kumochi_protocol::key_submission::BODY_LEN;

use super::PipeClient;

#[derive(Clone, Debug)]
pub(crate) enum KeySealer {
    #[cfg(windows)]
    Windows(kumochi_process::SameLogon),
    #[cfg(any(test, feature = "test-support"))]
    Detached,
    #[cfg(test)]
    Plain,
    #[cfg(test)]
    Refusing,
}

#[derive(Debug, thiserror::Error)]
#[error("the key frame couldn't be protected")]
pub(crate) struct SealError;

impl KeySealer {
    pub(crate) const ENABLED: bool = kumochi_protocol::constants::VERIFIED_KEY_ENTRY;

    pub(crate) fn admitted(control: &PipeClient) -> Option<Self> {
        #[cfg(windows)]
        return control.same_logon.map(Self::Windows);
        #[cfg(not(windows))]
        {
            let _ = control;
            None
        }
    }

    pub(crate) fn seal(&self, body: &mut [u8; BODY_LEN]) -> Result<(), SealError> {
        let _ = body;
        match *self {
            #[cfg(windows)]
            Self::Windows(proof) => proof.seal(body).map_err(|_| SealError),
            #[cfg(any(test, feature = "test-support"))]
            Self::Detached => {
                body.fill(0xa5);
                Ok(())
            }
            #[cfg(test)]
            Self::Plain => Ok(()),
            #[cfg(test)]
            Self::Refusing => Err(SealError),
        }
    }
}
