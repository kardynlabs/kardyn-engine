//! Write only the changed components. Preserve comments, line endings and prefab sources.
use super::Entry;
use anyhow::{Context, Result, ensure};

use std::{ops::Range, path::Path};

pub(super) fn patch(text: &str, entries: &[Entry]) -> Result<String> {
    let doc = toml_edit::Document::parse(text)?;
    let tables = doc
        .get("entities")
        .and_then(|i| i.as_array_of_tables())
        .context("expected [[entities]]")?;
    let mut changes: Vec<(Range<usize>, String)> = vec![];
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    for entry in entries.iter().filter(|e| e.current != e.saved) {
        let table = tables
            .iter()
            .find(|t| t.get("name").and_then(|i| i.as_str()) == Some(entry.name.as_str()))
            .context("entity missing")?;
        let transform = table.get("transform");
        let mut add = vec![];
        let old = &entry.saved;
        let new = &entry.current;
        for (key, a, b) in [
            ("position", old.position, new.position),
            ("rotation_deg", old.rotation_deg, new.rotation_deg),
            ("scale", old.scale, new.scale),
        ] {
            if a == b {
                continue;
            }
            if let Some(value) = transform.and_then(|t| t.get(key)) {
                let array = value.as_array().context("expected a transform array")?;
                ensure!(array.len() == 3, "expected three components");
                for i in 0..3 {
                    if a[i] != b[i] {
                        changes.push((
                            array
                                .get(i)
                                .and_then(|v| v.span())
                                .context("missing component span")?,
                            format!("{:?}", b[i]),
                        ));
                    }
                }
            } else {
                add.push(format!("{key} = {b:?}"));
            }
        }
        if add.is_empty() {
            continue;
        }
        if let Some(inline) = transform.and_then(|t| t.as_inline_table()) {
            let at = inline.span().context("inline transform")?.start + 1;
            let suffix = if inline.is_empty() { "" } else { ", " };
            changes.push((at..at, format!("{}{suffix}", add.join(", "))));
        } else {
            let (offset, block) = if let Some(t) = transform {
                let start = t.span().context("use an explicit transform table")?.start;
                ensure!(
                    text[start..].starts_with('['),
                    "use an explicit transform table"
                );
                (start, add.join(newline))
            } else {
                let end = table
                    .get("name")
                    .and_then(|v| v.span())
                    .context("entity name")?
                    .end;
                (end, format!("transform = {{ {} }}", add.join(", ")))
            };
            let at = text[offset..]
                .find('\n')
                .map_or(text.len(), |n| offset + n + 1);
            let prefix = if text[..at].ends_with('\n') {
                ""
            } else {
                newline
            };
            changes.push((at..at, format!("{prefix}{block}{newline}")));
        }
    }
    let mut result = text.to_owned();
    changes.sort_by_key(|e| e.0.start);
    for (span, value) in changes.into_iter().rev() {
        result.replace_range(span, &value);
    }
    Ok(result)
}

pub(super) fn save(path: &Path, text: &str, entries: &[Entry]) -> Result<String> {
    let next = patch(text, entries)?;
    // Resolve inherited values beside the original before accepting an edit.
    crate::scene_write::publish_checked(path, Some(text), &next, |parsed| {
        ensure!(
            parsed.entities.len() == entries.len()
                && parsed
                    .entities
                    .iter()
                    .zip(entries)
                    .all(|(e, v)| e.name == v.name && e.transform == v.current),
            "transform mismatch, check prefab edits"
        );
        Ok(())
    })?;
    Ok(next)
}
