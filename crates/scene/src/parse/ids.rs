use std::{
    collections::{BTreeMap, btree_map::Entry},
    fmt::{self, Write as _},
};

use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::value::{RawValue, to_raw_value};
use sha2::{Digest, Sha256};

use crate::{
    ErrorCode, Op, Record, StepError, Text, WireId,
    record::{Edge, Row, Series, Shape},
};

/// One draw-tool record before it takes on the durable call's identity.
#[derive(PartialEq, Clone)]
pub struct DrawRecord {
    /// Parsed record, with call-local placeholders for omitted ids.
    pub record: Record,
    /// Ordinal shown to the model for a step that didn't have a written id.
    pub step_position: Option<u32>,
    /// Visible text named by a box target, by put index. Never part of a scene record.
    pub target_text: Vec<(usize, Text)>,
    ids: Vec<usize>,
}

impl fmt::Debug for DrawRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DrawRecord")
            .field("step_position", &self.step_position)
            .field("omitted_ids", &self.ids.len())
            .finish_non_exhaustive()
    }
}

impl DrawRecord {
    /// Assigns the omitted ids to this call without changing authored ids.
    ///
    /// # Panics
    /// If the fixed ASCII digest spelling no longer fits the wire id format.
    #[must_use]
    pub fn for_call(mut self, run: u64, call: &str) -> Record {
        if let Record::Step(step) = &mut self.record {
            let scope = |kind: &str, id: &WireId| {
                let mut fingerprint = Sha256::new();
                fingerprint.update(run.to_le_bytes());
                fingerprint.update(id.as_str().as_bytes());
                fingerprint.update([0]);
                fingerprint.update(call.as_bytes());
                let seed = seed(fingerprint);
                format!("auto-{kind}-{seed}")
                    .try_into()
                    .expect("digest id fits the wire id format")
            };
            if self.step_position.is_some() {
                step.id = scope("s", &step.id);
            }
            for index in self.ids {
                if let Some(
                    Op::Edge(Edge { id, .. })
                    | Op::Row(Row { id, .. })
                    | Op::Series(Series { id, .. })
                    | Op::Shape(Shape { id, .. }),
                ) = step.put.get_mut(index)
                {
                    *id = scope("e", id);
                }
            }
        }
        self.record
    }

    /// The put positions of the objects whose id was omitted, in order.
    pub fn omitted_ids(&self) -> &[usize] {
        &self.ids
    }
}

#[derive(Default)]
pub(super) struct Omitted {
    step: bool,
    ids: Vec<usize>,
    pub(super) target_text: Vec<(usize, Text)>,
}

impl Omitted {
    pub(super) fn step_position(&self, index: u32) -> Option<u32> {
        self.step.then_some(index.max(1))
    }

    pub(super) fn parsed(self, record: Record, index: u32) -> DrawRecord {
        DrawRecord {
            record,
            step_position: self.step_position(index),
            ids: self.ids,
            target_text: self.target_text,
        }
    }
}

fn seed(hash: Sha256) -> String {
    let mut seed = String::with_capacity(28);
    for byte in &hash.finalize()[..14] {
        write!(seed, "{byte:02x}").expect("writing to a string cannot fail");
    }
    seed
}

pub(super) fn defaults(
    bytes: &[u8],
    index: u32,
    omitted: &mut Omitted,
) -> Result<Option<Vec<u8>>, StepError> {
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
    let seed = seed(fingerprint);

    let fields = &mut envelope.step.0;
    if let Entry::Vacant(id) = fields.entry("id".to_owned()) {
        id.insert(to_raw_value(&format!("auto-s-{seed}")).map_err(malformed)?);
        omitted.step = true;
    }
    if let Some(put) = fields.get_mut("put")
        && let Ok(mut ops) = serde_json::from_str::<Vec<Box<RawValue>>>(put.get())
    {
        for (slot, op) in ops.iter_mut().enumerate() {
            let Ok(mut object) = serde_json::from_str::<Unnamed>(op.get()) else {
                continue;
            };
            let (Unnamed::Edge(fields)
            | Unnamed::Row(fields)
            | Unnamed::Series(fields)
            | Unnamed::Shape(fields)) = &mut object;
            if let Entry::Vacant(id) = fields.0.entry("id".to_owned()) {
                id.insert(to_raw_value(&format!("auto-e-{seed}-{slot:x}")).map_err(malformed)?);
                *op = to_raw_value(&object).map_err(malformed)?;
                omitted.ids.push(slot);
            }
        }
        if !omitted.ids.is_empty() {
            *put = to_raw_value(&ops).map_err(malformed)?;
        }
    }
    (omitted.step || !omitted.ids.is_empty())
        .then(|| serde_json::to_vec(&envelope).map_err(malformed))
        .transpose()
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DrawStep {
    pub(super) step: Fields,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DrawBegin {
    pub(super) begin: Fields,
}

/// The kinds a call may leave without an id.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Unnamed {
    Edge(Fields),
    Row(Fields),
    Series(Fields),
    Shape(Fields),
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct Fields(pub(super) BTreeMap<String, Box<RawValue>>);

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
