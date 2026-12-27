use kumochi_protocol::key_submission::BODY_LEN;

use super::PipeClient;

#[cfg(target_os = "macos")]
#[derive(Clone, Debug)]
pub(crate) struct BoundControl(std::sync::Weak<PipeClient>);

#[derive(Clone, Debug)]
pub(crate) enum KeySealer {
    #[cfg(windows)]
    Windows(kumochi_process::SameLogon),
    #[cfg(target_os = "macos")]
    Mac(BoundControl),
    #[cfg(any(test, feature = "test-support"))]
    Detached(Result<(), SealError>),
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("the key frame couldn't be protected")]
pub(crate) struct SealError;

impl KeySealer {
    pub(crate) const ENABLED: bool = kumochi_protocol::constants::VERIFIED_KEY_ENTRY;

    pub(crate) fn admitted(control: &std::sync::Arc<PipeClient>) -> Option<Self> {
        #[cfg(windows)]
        return control.same_logon.map(Self::Windows);
        #[cfg(target_os = "macos")]
        {
            use kumochi_protocol::constants::ProductIdentity;

            (cfg!(all(
                debug_assertions,
                feature = "first-light",
                feature = "key-submission-acceptance"
            )) && ProductIdentity::ACTIVE == ProductIdentity::DEV
                && control.bound_control())
            .then(|| Self::Mac(BoundControl(std::sync::Arc::downgrade(control))))
        }
        #[cfg(not(any(windows, target_os = "macos")))]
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
            #[cfg(target_os = "macos")]
            Self::Mac(BoundControl(ref control)) => {
                if control.upgrade().is_some_and(|leg| leg.bound_control()) {
                    Ok(())
                } else {
                    zeroize::Zeroize::zeroize(body);
                    Err(SealError)
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::Detached(result) => result,
        }
    }
}
