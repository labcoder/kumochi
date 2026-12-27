//! JSON read exactly as written, and a scanner over the members of JSON already read.

use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use zeroize::Zeroizing;

/// `bytes` as one JSON value read exactly as written: a member name repeated in any object is
/// refused, since readers differ on which copy counts. Names are read as plain strings, so no
/// object is taken for `serde_json`'s embedded raw value, which the brain's `raw_value` feature
/// would otherwise read.
pub(crate) fn literal(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice::<Literal>(bytes).map(|Literal(value)| value)
}

/// `json` with `pieces`, each an offset in it and a length, inserted in order and filled by
/// `write`, in one zeroing buffer of exactly the new length. None for an offset past the end or
/// before the last one's, or when `write` refuses.
pub(crate) fn spliced(
    json: &[u8],
    pieces: &[(usize, usize)],
    mut write: impl FnMut(usize, &mut [u8]) -> Option<()>,
) -> Option<Zeroizing<Vec<u8>>> {
    let added: usize = pieces.iter().map(|&(_, len)| len).sum();
    let mut bytes = Zeroizing::new(vec![0; json.len() + added]);
    let (mut read, mut rest) = (0, bytes.as_mut_slice());
    for (index, &(at, len)) in pieces.iter().enumerate() {
        let kept = json.get(read..at)?;
        let (before, after) = rest.split_at_mut(kept.len());
        before.copy_from_slice(kept);
        let (piece, after) = after.split_at_mut(len);
        write(index, piece)?;
        (read, rest) = (at, after);
    }
    rest.copy_from_slice(&json[read..]);
    Some(bytes)
}

/// The members of `object` in order, each name decoded and each value exactly as written; None
/// when `object` isn't one object. A scanner for JSON already parsed, not a validator: it
/// accepts repeated names and values that [`literal`] refuses, so [`rows`] can set them aside.
pub(crate) fn members(object: &str) -> Option<Vec<(String, &str)>> {
    let bytes = object.as_bytes();
    let mut at = space(bytes, 0);
    if bytes.get(at) != Some(&b'{') {
        return None;
    }
    at = space(bytes, at + 1);
    let mut members = Vec::new();
    if bytes.get(at) == Some(&b'}') {
        return (space(bytes, at + 1) == bytes.len()).then_some(members);
    }
    loop {
        let named = end::<{ usize::MAX }>(bytes, at)?;
        let name = serde_json::from_str(object.get(at..named)?).ok()?;
        at = space(bytes, named);
        if bytes.get(at) != Some(&b':') {
            return None;
        }
        let start = space(bytes, at + 1);
        let stop = end::<{ usize::MAX }>(bytes, start)?;
        members.push((name, object.get(start..stop)?));
        at = space(bytes, stop);
        match bytes.get(at) {
            Some(b',') => at = space(bytes, at + 1),
            Some(b'}') => return (space(bytes, at + 1) == bytes.len()).then_some(members),
            _ => return None,
        }
    }
}

/// The objects in `object`'s one array named `name`, in valid JSON, each read member by member:
/// a member [`literal`] refuses, or whose name its object repeats, is absent, so an ambiguous
/// field counts for nothing while the rest of its row still reads. None for any other shape.
pub(crate) fn rows(object: &str, name: &str) -> Option<Vec<Value>> {
    let mut named = members(object)?
        .into_iter()
        .filter(|(member, _)| member == name);
    let (Some((_, array)), None) = (named.next(), named.next()) else {
        return None;
    };
    elements(array)?.into_iter().map(row).collect()
}

fn row(object: &str) -> Option<Value> {
    let mut row = Map::new();
    let mut refused = Vec::new();
    for (name, value) in members(object)? {
        match literal(value.as_bytes()) {
            Ok(value) if !row.contains_key(&name) => {
                row.insert(name, value);
            }
            _ => refused.push(name),
        }
    }
    for name in &refused {
        row.remove(name);
    }
    Some(Value::Object(row))
}

fn elements(array: &str) -> Option<Vec<&str>> {
    let bytes = array.as_bytes();
    let mut at = space(bytes, 0);
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    at = space(bytes, at + 1);
    let mut elements = Vec::new();
    if bytes.get(at) == Some(&b']') {
        return (space(bytes, at + 1) == bytes.len()).then_some(elements);
    }
    loop {
        let stop = end::<{ usize::MAX }>(bytes, at)?;
        elements.push(array.get(at..stop)?);
        at = space(bytes, stop);
        match bytes.get(at) {
            Some(b',') => at = space(bytes, at + 1),
            Some(b']') => return (space(bytes, at + 1) == bytes.len()).then_some(elements),
            _ => return None,
        }
    }
}

/// Whether already validated JSON is an object within `LIMIT` nested containers.
pub(crate) fn object_within_depth<const LIMIT: usize>(object: &str) -> bool {
    let bytes = object.as_bytes();
    let start = space(bytes, 0);
    bytes.get(start) == Some(&b'{')
        && end::<LIMIT>(bytes, start).is_some_and(|stop| space(bytes, stop) == bytes.len())
}

fn space(bytes: &[u8], mut at: usize) -> usize {
    while bytes
        .get(at)
        .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
    {
        at += 1;
    }
    at
}

/// Where the value starting at `at` ends, in JSON already read: only strings and brackets
/// need tracking, since a scalar runs to the next delimiter.
fn end<const LIMIT: usize>(bytes: &[u8], mut at: usize) -> Option<usize> {
    let mut depth = 0_usize;
    loop {
        match *bytes.get(at)? {
            b'"' => {
                at += 1;
                loop {
                    match *bytes.get(at)? {
                        b'\\' => at += 2,
                        b'"' => break,
                        _ => at += 1,
                    }
                }
                at += 1;
            }
            b'{' | b'[' => {
                depth += 1;
                if depth > LIMIT {
                    return None;
                }
                at += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                at += 1;
            }
            _ if depth == 0 => {
                while bytes.get(at).is_some_and(|byte| {
                    !matches!(byte, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
                }) {
                    at += 1;
                }
                return Some(at);
            }
            _ => at += 1,
        }
        if depth == 0 {
            return Some(at);
        }
    }
}

struct Literal(Value);

impl<'de> Deserialize<'de> for Literal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Literally)
    }
}

struct Literally;

impl<'de> Visitor<'de> for Literally {
    type Value = Literal;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Literal, E> {
        Ok(Literal(value.into()))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Literal, E> {
        Ok(Literal(value.into()))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Literal, E> {
        Ok(Literal(value.into()))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Literal, E> {
        Ok(Literal(value.into()))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Literal, E> {
        Ok(Literal(value.into()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Literal, E> {
        Ok(Literal(Value::Null))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Literal, A::Error> {
        let mut items = Vec::new();
        while let Some(Literal(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Literal(Value::Array(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Literal, A::Error> {
        let mut object = Map::new();
        while let Some(name) = map.next_key::<String>()? {
            let Literal(value) = map.next_value()?;
            if object.insert(name, value).is_some() {
                return Err(de::Error::custom("a repeated member name"));
            }
        }
        Ok(Literal(Value::Object(object)))
    }
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
