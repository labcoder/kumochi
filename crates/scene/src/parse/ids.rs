use std::{
    collections::{BTreeMap, btree_map::Entry},
    fmt::{self, Write as _},
};

use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::value::{RawValue, to_raw_value};
use sha2::{Digest, Sha256};

use crate::{ErrorCode, StepError};

pub(super) fn defaults(bytes: &[u8], index: u32) -> Result<Option<Vec<u8>>, StepError> {
    let mut envelope = super::decode::<DrawStep>(bytes)?;
    let malformed = |_| StepError::new(ErrorCode::Malformed);
    let mut canonical: serde_json::Value = serde_json::from_slice(bytes).map_err(malformed)?;
    if let Some(ops) = canonical
        .get_mut("step")
        .and_then(|step| step.get_mut("put"))
        .and_then(serde_json::Value::as_array_mut)
    {
        for op in ops {
            for kind in ["highlight", "callout"] {
                if let Some(bounds) = op
                    .get_mut(kind)
                    .and_then(|mark| mark.get_mut("target"))
                    .and_then(|target| target.get_mut("box"))
                {
                    *bounds = serde_json::Value::Null;
                }
            }
        }
    }
    canonical.sort_all_objects();
    let mut fingerprint = Sha256::new();
    fingerprint.update(index.to_le_bytes());
    fingerprint.update(serde_json::to_vec(&canonical).map_err(malformed)?);
    let mut seed = String::with_capacity(28);
    for byte in &fingerprint.finalize()[..14] {
        write!(seed, "{byte:02x}").expect("writing to a string cannot fail");
    }

    let fields = &mut envelope.step.0;
    let mut changed = false;
    if let Entry::Vacant(id) = fields.entry("id".to_owned()) {
        id.insert(to_raw_value(&format!("auto-s-{seed}")).map_err(malformed)?);
        changed = true;
    }
    if let Some(put) = fields.get_mut("put")
        && let Ok(mut ops) = serde_json::from_str::<Vec<Box<RawValue>>>(put.get())
    {
        let mut changed_put = false;
        for (slot, op) in ops.iter_mut().enumerate() {
            let Ok(mut edge) = serde_json::from_str::<DrawEdge>(op.get()) else {
                continue;
            };
            if let Entry::Vacant(id) = edge.edge.0.entry("id".to_owned()) {
                id.insert(to_raw_value(&format!("auto-e-{seed}-{slot:x}")).map_err(malformed)?);
                *op = to_raw_value(&edge).map_err(malformed)?;
                changed_put = true;
            }
        }
        if changed_put {
            *put = to_raw_value(&ops).map_err(malformed)?;
            changed = true;
        }
    }
    changed
        .then(|| serde_json::to_vec(&envelope).map_err(malformed))
        .transpose()
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DrawStep {
    step: Fields,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DrawEdge {
    edge: Fields,
}

#[derive(Serialize)]
#[serde(transparent)]
struct Fields(BTreeMap<String, Box<RawValue>>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Fields;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("fields without duplicate keys")
            }

            fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Fields, M::Error> {
                let mut fields = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if fields.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate field"));
                    }
                }
                Ok(Fields(fields))
            }
        }
        d.deserialize_map(Visitor)
    }
}
