//! Node shape names a model writes that the format doesn't have.

use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};

use super::ids::{DrawStep, Fields};
use crate::{ErrorCode, StepError, record::NodeShape};

/// The step with each unknown node shape name left out, so those nodes are plain boxes.
pub(super) fn known(bytes: &[u8]) -> Result<Vec<u8>, StepError> {
    let malformed = |_| StepError::new(ErrorCode::Malformed);
    let mut envelope = super::decode::<DrawStep>(bytes)?;
    if let Some(put) = envelope.step.0.get_mut("put") {
        let mut ops: Vec<Box<RawValue>> = serde_json::from_str(put.get()).map_err(malformed)?;
        for op in &mut ops {
            let Ok(mut node) = serde_json::from_str::<DrawNode>(op.get()) else {
                continue;
            };
            let unknown = node.node.0.get("shape").is_some_and(|shape| {
                serde_json::from_str::<String>(shape.get()).is_ok()
                    && serde_json::from_str::<NodeShape>(shape.get()).is_err()
            });
            if unknown {
                node.node.0.remove("shape");
                *op = to_raw_value(&node).map_err(malformed)?;
            }
        }
        *put = to_raw_value(&ops).map_err(malformed)?;
    }
    serde_json::to_vec(&envelope).map_err(malformed)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DrawNode {
    node: Fields,
}
