//! The bundle's property lists, and the catalog text they carry.

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::Value;

/// A one-line message from the shell's catalog, which holds no placeable or continuation for a
/// bundle to resolve. Like Fluent, it trims the value.
pub(super) fn catalog_line(catalog: &str, id: &str) -> Result<String> {
    let mut lines = catalog.lines();
    let text = lines
        .by_ref()
        .find_map(|line| line.strip_prefix(id)?.strip_prefix(" ="))
        .with_context(|| format!("the shell catalog has no {id}"))?
        .trim();
    ensure!(
        !text.is_empty()
            && !text.contains(['{', '}'])
            && lines
                .find(|line| !line.trim().is_empty())
                .is_none_or(|next| !next.starts_with(' ')),
        "the shell catalog's {id} isn't one plain line"
    );
    Ok(text.to_owned())
}

/// A property list of strings, booleans and arrays of strings, all the bundle needs.
pub(super) fn plist(value: &Value) -> Result<String> {
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    fn write(out: &mut String, value: &Value) -> Result<()> {
        match value {
            Value::String(text) => {
                out.push_str("<string>");
                out.push_str(&escape(text));
                out.push_str("</string>");
            }
            Value::Bool(true) => out.push_str("<true/>"),
            Value::Bool(false) => out.push_str("<false/>"),
            Value::Array(items) => {
                out.push_str("<array>");
                for item in items {
                    write(out, item)?;
                }
                out.push_str("</array>");
            }
            Value::Object(map) => {
                out.push_str("<dict>");
                for (key, item) in map {
                    out.push_str("<key>");
                    out.push_str(&escape(key));
                    out.push_str("</key>");
                    write(out, item)?;
                }
                out.push_str("</dict>");
            }
            Value::Null | Value::Number(_) => {
                bail!("a bundle property list holds no number or null")
            }
        }
        Ok(())
    }
    let mut out = String::from(concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        "\n",
        r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#,
        "\n",
        r#"<plist version="1.0">"#
    ));
    write(&mut out, value)?;
    out.push_str("</plist>\n");
    Ok(out)
}
