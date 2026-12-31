//! JSON values that can nest as deep as memory allows.
//!
//! `serde_json` reads, writes and drops a value on the call stack, one frame
//! per level.

#[allow(unused_imports)]
use crate::prelude::*;

use core::ops::Deref;

use serde_json::{Map, Value};

/// A value that is dropped without the call stack.
#[derive(Default)]
pub(crate) struct Json(Value);

impl Json {
    /// Take the value out.
    pub(crate) fn into_value(mut self) -> Value {
        self.0.take()
    }
}

impl From<Value> for Json {
    fn from(value: Value) -> Self {
        Self(value)
    }
}

impl Deref for Json {
    type Target = Value;

    fn deref(&self) -> &Value {
        &self.0
    }
}

impl Drop for Json {
    fn drop(&mut self) {
        let mut rest = vec![self.0.take()];
        while let Some(value) = rest.pop() {
            match value {
                Value::Array(list) => rest.extend(list),
                Value::Object(map) => rest.extend(map.into_iter().map(|(_, value)| value)),
                _ => {}
            }
        }
    }
}

/// `value` for a message.
pub(crate) fn shown(value: &Value) -> String {
    const DEEPEST: usize = 64;
    let mut look = vec![(value, 0)];
    while let Some((value, depth)) = look.pop() {
        if depth > DEEPEST {
            return "a deeply nested value".to_string();
        }
        match value {
            Value::Array(list) => look.extend(list.iter().map(|v| (v, depth + 1))),
            Value::Object(map) => look.extend(map.values().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    value.to_string()
}

/// An array or object that is not closed yet.
pub(crate) enum Open {
    Array(Vec<Json>),
    /// With the key of the value being read.
    Object(Vec<(String, Json)>, String),
}

impl Open {
    /// Set the key of the next value. An array has none.
    pub(crate) fn set_key(&mut self, next: String) {
        if let Self::Object(_, key) = self {
            *key = next;
        }
    }

    pub(crate) fn add(&mut self, value: Json) {
        match self {
            Self::Array(list) => list.push(value),
            Self::Object(entries, key) => entries.push((core::mem::take(key), value)),
        }
    }

    pub(crate) fn close(self) -> Json {
        Json(match self {
            Self::Array(list) => list.into_iter().map(Json::into_value).collect(),
            Self::Object(entries, _) => {
                let mut map = Map::new();
                for (key, value) in entries {
                    // A repeated key keeps its last value.
                    drop(map.insert(key, value.into_value()).map(Json));
                }
                Value::Object(map)
            }
        })
    }
}

/// Read JSON text. The error is a message.
pub(crate) fn read(text: &str) -> Result<Json, String> {
    let mut reader = Reader { text, at: 0 };
    let mut open: Vec<Open> = Vec::new();
    loop {
        let mut value = if reader.next_is('[') {
            if !reader.next_is(']') {
                open.push(Open::Array(Vec::new()));
                continue;
            }
            Json(Value::Array(Vec::new()))
        } else if reader.next_is('{') {
            if !reader.next_is('}') {
                open.push(Open::Object(Vec::new(), reader.key()?));
                continue;
            }
            Json(Value::Object(Map::new()))
        } else {
            Json(reader.scalar()?)
        };
        // Put it where it belongs, and close what ends after it.
        loop {
            let Some(around) = open.last_mut() else {
                reader.skip_space();
                return if reader.at == text.len() {
                    Ok(value)
                } else {
                    Err(reader.error("trailing characters"))
                };
            };
            around.add(value);
            let in_array = matches!(around, Open::Array(_));
            if reader.next_is(',') {
                if !in_array {
                    around.set_key(reader.key()?);
                }
                break;
            }
            let end = if in_array { ']' } else { '}' };
            if !reader.next_is(end) {
                return Err(reader.error(&format!("expected `,` or `{end}`")));
            }
            value = open.pop().map(Open::close).unwrap_or_default();
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn error(&self, what: &str) -> String {
        let before = &self.text[..self.at];
        let line = before.matches('\n').count() + 1;
        let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
        format!("{what} at line {line} column {column}")
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    fn next_is(&mut self, c: char) -> bool {
        self.skip_space();
        let found = self.rest().starts_with(c);
        self.at += usize::from(found);
        found
    }

    fn key(&mut self) -> Result<String, String> {
        self.skip_space();
        match self.scalar()? {
            Value::String(key) if self.next_is(':') => Ok(key),
            Value::String(_) => Err(self.error("expected `:`")),
            _ => Err(self.error("key must be a string")),
        }
    }

    /// A string, a number, `true`, `false` or `null`.
    fn scalar(&mut self) -> Result<Value, String> {
        self.skip_space();
        let rest = self.rest();
        let len = if rest.starts_with('"') {
            let mut escaped = false;
            let end = rest.bytes().skip(1).position(|b| {
                let ends = b == b'"' && !escaped;
                escaped = b == b'\\' && !escaped;
                ends
            });
            end.map_or(rest.len(), |i| i + 2)
        } else {
            rest.find([',', ':', '[', ']', '{', '}', ' ', '\t', '\n', '\r'])
                .unwrap_or(rest.len())
        };
        let value =
            serde_json::from_str(&rest[..len]).map_err(|_| self.error("expected a value"))?;
        self.at += len;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_reads_as_serde_json_reads_it() {
        for text in [
            r#"{"a": [1, -2.5e3, true, null, "x\"]\\"], "b": {}, "c": [], "a": {"d": [[]]}}"#,
            " [ ] ",
            "{}",
            "\"\\u3042あ\"",
            "[1,\n {\"k\" : [ {} , [ ] ]}]",
        ] {
            let want: Value = serde_json::from_str(text).unwrap();
            assert_eq!(*read(text).unwrap(), want, "{text}");
        }
    }

    #[test]
    fn malformed_text_is_an_error() {
        for text in [
            "",
            "[",
            "[1",
            "[1,",
            "[1,]",
            "[1 2]",
            "{",
            "{\"a\"",
            "{\"a\":",
            "{\"a\":1,}",
            "{1:2}",
            "{\"a\" 1}",
            "[}",
            "[]]",
            "\"a",
            "[nul]",
            "[01]",
            "]",
            "{\"a\":1]",
        ] {
            assert!(serde_json::from_str::<Value>(text).is_err(), "{text}");
            assert!(read(text).is_err(), "{text}");
        }
        let deep = format!("{}1", "[".repeat(1_000));
        assert_eq!(
            read(&deep).err().unwrap(),
            "expected `,` or `]` at line 1 column 1002"
        );
    }

    #[test]
    fn a_deep_value_reads_shows_and_drops() {
        let n = 200_000;
        let value = read(&format!("{}1{}", "[".repeat(n), "]".repeat(n))).unwrap();
        assert_eq!(shown(&value), "a deeply nested value");
        assert_eq!(shown(&serde_json::json!({"a": [1]})), r#"{"a":[1]}"#);
    }
}
