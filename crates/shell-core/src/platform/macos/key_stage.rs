//! The Mac key-stage writer: a pasted key's chunks added to the instance group by storage's exact
//! selector, add-only. Only the `key-paste-acceptance` build routes `write_key_stage` here, until
//! the signed paste checks admit the key row.

use kumochi_protocol::message::KeyStageId;
use kumochi_storage::StageWriter;

use super::super::credential::{PastedAnthropicKey, StageError, StagePermit, write_stage};

/// Admits this process as the shell before any item call, then adds each chunk once.
pub(in crate::platform) fn write(
    permit: StagePermit,
    key: PastedAnthropicKey,
) -> Result<KeyStageId, StageError> {
    let writer = StageWriter::admit().map_err(|_| StageError::Unsupported)?;
    write_stage(permit, key, |target, chunk| {
        writer.add(target, chunk).map_err(|_| StageError::Store)
    })
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::KeyStagePlan;
    use zeroize::Zeroizing;

    use super::*;

    #[test]
    fn a_process_without_the_shells_entitlements_is_refused_before_any_item_call() {
        let key = PastedAnthropicKey::new(kumochi_protocol::Secret::new(Zeroizing::new(format!(
            "sk-ant-api{}",
            "x".repeat(90)
        ))))
        .expect("valid fixture");
        let permit = StagePermit::new(KeyStagePlan {
            id: KeyStageId([0xab; 16]),
            len: 99,
        });
        assert_eq!(write(permit, key), Err(StageError::Unsupported));
    }
}
