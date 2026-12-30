use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, ops::Range};

struct Field {
    key: usize,
    value: Range<usize>,
    comma: Option<usize>,
}

pub struct Document {
    source: String,
    fields: BTreeMap<String, Field>,
    close: usize,
    pub data: Map<String, Value>,
}

type Markers = Vec<(usize, u8)>;

// Mask comments without shifting offsets. Only top-level scalar fields are edited;
// serde_json still validates the complete structure, including untouched values.
fn structure(source: &str) -> Result<(Vec<u8>, Markers)> {
    let mut clean = source.as_bytes().to_vec();
    if source.starts_with('\u{feff}') {
        clean[..3].fill(b' ');
    }
    let mut markers = vec![];
    let mut depth = 0usize;
    let mut comma = None;
    let mut i = 0;
    while i < clean.len() {
        let ch = clean[i];
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if ch == b'/' {
            let start = i;
            match clean.get(i + 1) {
                Some(b'/') => {
                    i += 2;
                    while i < clean.len() && !matches!(clean[i], b'\r' | b'\n') {
                        i += 1;
                    }
                }
                Some(b'*') => {
                    i += 2;
                    while i + 1 < clean.len() && &clean[i..i + 2] != b"*/" {
                        i += 1;
                    }
                    ensure!(i + 1 < clean.len(), "Unclosed settings comment");
                    i += 2;
                }
                _ => bail!("Invalid comment in settings"),
            }
            clean[start..i].fill(b' ');
            continue;
        }
        if matches!(ch, b'}' | b']')
            && let Some(last) = comma
        {
            clean[last] = b' ';
        }
        comma = (ch == b',').then_some(i);
        match ch {
            b'"' => {
                i += 1;
                while i < clean.len() && clean[i] != b'"' {
                    i += if clean[i] == b'\\' { 2 } else { 1 };
                }
                ensure!(i < clean.len(), "Unclosed settings string");
            }
            b'{' | b'[' => {
                if depth == 0 {
                    markers.push((i, ch));
                }
                depth += 1;
                ensure!(depth <= 100, "Settings are too deeply nested");
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1).context("Unexpected closing bracket")?;
                if depth == 0 {
                    markers.push((i, ch));
                }
            }
            b',' | b':' if depth == 1 => {
                markers.push((i, ch));
                ensure!(markers.len() <= 32_768, "Too many top-level settings");
            }
            _ => {}
        }
        i += 1;
    }
    Ok((clean, markers))
}

fn trim(bytes: &[u8], mut start: usize, mut end: usize) -> Range<usize> {
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    start..end
}

impl Document {
    pub fn parse(source: String) -> Result<Self> {
        let (clean, markers) = structure(&source)?;
        let data: Map<String, Value> = serde_json::from_slice(&clean).map_err(|e| {
            anyhow::anyhow!(
                "Expected a valid settings object (line {}, column {})",
                e.line(),
                e.column()
            )
        })?;
        ensure!(
            markers.len() >= 2 && markers[0].1 == b'{' && markers.last().unwrap().1 == b'}',
            "Expected a settings object"
        );
        let close = markers.last().unwrap().0;
        let mut start = markers[0].0 + 1;
        let mut colon = None;
        let mut fields = BTreeMap::new();
        for &(at, token) in &markers[1..] {
            if token == b':' {
                colon = Some(at);
            } else if let Some(split) = colon.take() {
                let key = trim(&clean, start, split);
                let name: String =
                    serde_json::from_slice(&clean[key.clone()]).context("Invalid settings name")?;
                let field = Field {
                    key: key.start,
                    value: trim(&clean, split + 1, at),
                    comma: (token == b',').then_some(at),
                };
                ensure!(
                    fields.insert(name, field).is_none(),
                    "Duplicate top-level setting; resolve it in the application first"
                );
                start = at + 1;
            } else {
                ensure!(token == b'}', "Unexpected separator in settings");
            }
        }
        ensure!(
            data.len() == fields.len(),
            "Could not safely identify settings"
        );
        Ok(Self {
            source,
            fields,
            close,
            data,
        })
    }

    pub fn patched(&self, changes: &BTreeMap<String, Option<Value>>) -> Result<String> {
        let mut expected = self.data.clone();
        let mut edits = Vec::new();
        let mut additions = vec![];
        let mut last = None;
        let mut last_kept = None;
        for (key, field) in &self.fields {
            last = Some(last.map_or(field, |f: &Field| if f.key > field.key { f } else { field }));
            if changes.get(key) == Some(&None) {
                edits.push((
                    field.key..field.comma.map_or(field.value.end, |n| n + 1),
                    String::new(),
                ));
            } else {
                last_kept = Some(
                    last_kept.map_or(field, |f: &Field| if f.key > field.key { f } else { field }),
                );
            }
        }
        for (key, value) in changes {
            if let Some(value) = value {
                expected.insert(key.clone(), value.clone());
                let encoded = serde_json::to_string(value)?;
                if let Some(field) = self.fields.get(key) {
                    edits.push((field.value.clone(), encoded));
                } else {
                    additions.push(format!("    {}: {encoded}", serde_json::to_string(key)?));
                }
            } else {
                expected.remove(key);
            }
        }
        if !additions.is_empty() {
            let nl = if self.source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            if let Some(field) = last_kept
                && field.comma.is_none()
            {
                edits.push((field.value.end..field.value.end, ",".into()));
            }
            let insert = format!("{nl}{}{nl}", additions.join(&format!(",{nl}")));
            edits.push((self.close..self.close, insert));
        } else if last.is_some_and(|f| f.comma.is_none())
            && let Some(at) = last_kept.and_then(|f| f.comma)
        {
            edits.push((at..at + 1, String::new()));
        }
        edits.sort_by_key(|(range, _)| range.start);
        let mut result = self.source.clone();
        for (range, text) in edits.into_iter().rev() {
            result.replace_range(range, &text);
        }
        ensure!(
            Self::parse(result.clone())?.data == expected,
            "Settings did not round-trip safely"
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_bom_comments_nested_values_and_unrelated_strings() {
        let source = "\u{feff}{\r\n // heading\r\n \"other\": [ {\"data\":\"//{}\\\"\",}, ],\r\n \"zoom\": /* note */ 3, // keep\r\n}\r\n";
        let doc = Document::parse(source.into()).unwrap();
        let result = doc
            .patched(&BTreeMap::from([
                ("zoom".into(), Some(json!(5))),
                ("tabs".into(), Some(json!(false))),
            ]))
            .unwrap();
        assert!(result.starts_with("\u{feff}{\r\n // heading\r\n"));
        assert!(result.contains("[ {\"data\":\"//{}\\\"\",}, ]"));
        assert!(result.contains("/* note */ 5, // keep"));
        let undo = Document::parse(result)
            .unwrap()
            .patched(&BTreeMap::from([
                ("zoom".into(), Some(json!(3))),
                ("tabs".into(), None),
            ]))
            .unwrap();
        assert_eq!(Document::parse(undo).unwrap().data, doc.data);
    }

    #[test]
    fn handles_compact_objects_and_rejects_ambiguous_keys() {
        let doc = Document::parse(r#"{"a":1,"b":2}"#.into()).unwrap();
        let result = doc
            .patched(&BTreeMap::from([("c".into(), Some(json!(3)))]))
            .unwrap();
        let undo = Document::parse(result)
            .unwrap()
            .patched(&BTreeMap::from([("b".into(), None), ("c".into(), None)]))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&undo).unwrap(),
            json!({"a":1})
        );
        for bad in [
            r#"{"a":1,"\u0061":2}"#,
            "{\"a\": 1 /*",
            "[]",
            "{,}",
            "{\"a\": 1,,}",
        ] {
            assert!(Document::parse(bad.into()).is_err());
        }
    }
}
