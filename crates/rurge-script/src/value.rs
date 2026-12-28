//! Interchange value between scripts and host (`phase 5 M3 design 10.1, 12`),
//! plus lossless Latin-1 byte-to-string helpers for binary and HTTP header
//! round-trips.

use std::collections::HashMap;
use std::fmt;

use bytes::Bytes;

/// Maximum nesting depth allowed when converting JS values to [`Value`]
/// (`phase 5 M3 design 10.1`).
pub const MAX_VALUE_DEPTH: usize = 32;

/// Host/script interchange value (`phase 5 M3 design 10.1`).
///
/// Hand-written [`fmt::Debug`] redacts string and byte contents to byte
/// lengths and prints object keys with redacted values (`phase 5 M3 design 12`).
#[derive(Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Bytes(Bytes),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct ObjectEntries<'a>(&'a [(String, Value)]);

        impl fmt::Debug for ObjectEntries<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let mut map = f.debug_map();
                for (key, value) in self.0 {
                    map.entry(key, value);
                }
                map.finish()
            }
        }

        match self {
            Value::Null => f.write_str("Null"),
            Value::Bool(b) => f.debug_tuple("Bool").field(b).finish(),
            Value::Number(n) => f.debug_tuple("Number").field(n).finish(),
            Value::String(s) => write!(f, "String({} bytes)", s.len()),
            Value::Bytes(b) => write!(f, "Bytes({} bytes)", b.len()),
            Value::Array(items) => f.debug_tuple("Array").field(items).finish(),
            Value::Object(entries) => f
                .debug_tuple("Object")
                .field(&ObjectEntries(entries))
                .finish(),
        }
    }
}

/// Encodes each byte as the Unicode scalar value `U+0000..=U+00FF` (Latin-1 /
/// Fetch ByteString).
pub fn encode_latin1(bytes: &[u8]) -> String {
    let non_ascii = bytes.iter().filter(|&&b| b >= 0x80).count();
    let mut out = String::with_capacity(bytes.len() + non_ascii);
    for &b in bytes {
        out.push(char::from(b));
    }
    out
}

/// The header representation shared by script hooks and $httpClient.
/// Object mode preserves the first occurrence's position for each name.
pub fn encode_headers<'a>(
    fields: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    full: bool,
) -> Value {
    if full {
        return Value::Array(
            fields
                .into_iter()
                .map(|(name, value)| {
                    Value::Object(vec![
                        ("field".into(), Value::String(name.to_owned())),
                        ("value".into(), Value::String(encode_latin1(value))),
                    ])
                })
                .collect(),
        );
    }
    let mut indices = HashMap::<String, usize>::new();
    let mut entries = Vec::<(String, String)>::new();
    for (name, value) in fields {
        let name = name.to_ascii_lowercase();
        if let Some(&index) = indices.get(&name) {
            if name != "set-cookie" {
                let joined = &mut entries[index].1;
                joined.push_str(if name == "cookie" { "; " } else { ", " });
                joined.push_str(&encode_latin1(value));
            }
        } else {
            indices.insert(name.clone(), entries.len());
            entries.push((name, encode_latin1(value)));
        }
    }
    Value::Object(
        entries
            .into_iter()
            .map(|(name, value)| (name, Value::String(value)))
            .collect(),
    )
}

/// Decodes a Latin-1 string back into raw bytes, returning `None` if any
/// character is above `U+00FF`.
pub fn decode_latin1(text: &str) -> Option<Vec<u8>> {
    if text.is_ascii() {
        return Some(text.as_bytes().to_vec());
    }
    let mut count = 0usize;
    for ch in text.chars() {
        if u32::from(ch) > 0xFF {
            return None;
        }
        count += 1;
    }
    let mut out = Vec::with_capacity(count);
    for ch in text.chars() {
        out.push(ch as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;

    #[test]
    fn value_debug_redacts_strings_bytes_and_object_values() {
        assert_eq!(MAX_VALUE_DEPTH, 32);

        let string_val = Value::String("Bearer S3CR3T-token".to_string());
        let bytes_val = Value::Bytes(Bytes::from_static(b"S3CR3T-body"));
        let array_val = Value::Array(vec![
            Value::String("S3CR3T-arr".to_string()),
            Value::Bytes(Bytes::from_static(b"S3CR3T-bin")),
            Value::Null,
            Value::Bool(true),
            Value::Number(42.5),
        ]);
        let object_val = Value::Object(vec![
            (
                "authorization".to_string(),
                Value::String("Bearer S3CR3T-header".to_string()),
            ),
            (
                "body".to_string(),
                Value::Bytes(Bytes::from_static(b"S3CR3T-payload")),
            ),
            ("items".to_string(), array_val.clone()),
            (
                "nested".to_string(),
                Value::Object(vec![
                    (
                        "secret_field".to_string(),
                        Value::String("S3CR3T-deep".to_string()),
                    ),
                    ("count".to_string(), Value::Number(3.0)),
                    ("ok".to_string(), Value::Bool(true)),
                    ("empty".to_string(), Value::Null),
                ]),
            ),
        ]);

        let string_dbg = format!("{string_val:?}");
        assert!(!string_dbg.contains("S3CR3T"), "{string_dbg}");
        assert!(string_dbg.contains("19 bytes"), "{string_dbg}");

        let bytes_dbg = format!("{bytes_val:?}");
        assert!(!bytes_dbg.contains("S3CR3T"), "{bytes_dbg}");
        assert!(bytes_dbg.contains("11 bytes"), "{bytes_dbg}");

        let array_dbg = format!("{array_val:?}");
        assert!(!array_dbg.contains("S3CR3T"), "{array_dbg}");
        assert!(array_dbg.contains("10 bytes"), "{array_dbg}");

        let object_dbg = format!("{object_val:?}");
        assert!(!object_dbg.contains("S3CR3T"), "{object_dbg}");
        for key in [
            "authorization",
            "body",
            "items",
            "nested",
            "secret_field",
            "count",
            "ok",
            "empty",
        ] {
            assert!(
                object_dbg.contains(key),
                "missing key `{key}` in {object_dbg}"
            );
        }
        assert!(object_dbg.contains("20 bytes"), "{object_dbg}");
        assert!(object_dbg.contains("14 bytes"), "{object_dbg}");
        assert!(object_dbg.contains("11 bytes"), "{object_dbg}");
    }

    #[test]
    fn latin1_round_trip_covers_all_256_byte_values_and_rejects_above_u00ff() {
        assert_eq!(encode_latin1(&[]), "");
        assert_eq!(decode_latin1(""), Some(Vec::new()));

        let all_bytes: Vec<u8> = (0u8..=255u8).collect();
        let encoded = encode_latin1(&all_bytes);
        assert_eq!(encoded.chars().count(), 256);
        assert_eq!(decode_latin1(&encoded), Some(all_bytes));

        assert_eq!(decode_latin1("\u{00FF}"), Some(vec![0xFF]));
        assert_eq!(decode_latin1("ok\u{0100}"), None);
        assert_eq!(decode_latin1("prefix\u{4E2D}suffix"), None);
    }
}
