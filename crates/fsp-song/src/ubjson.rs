//! Big-endian UBJSON decoder, Studio Pro-style encoder, and byte-span scanner.
//!
//! Used for `Performances/*.musicx` (MIDI notes & CC lanes) and `Envelopes/*.envelopex`
//! (automation envelopes).

use fsp_core::error::{FspError, Result};

/// A decoded UBJSON value preserving object key insertion order.
#[derive(Debug, Clone, PartialEq)]
pub enum UbValue {
    /// `Z`
    Null,
    /// `T` / `F`
    Bool(bool),
    /// `i` (i8), `U` (u8), `I` (i16), `l` (i32), `L` (i64)
    Int(i64),
    /// `d` (f32) or `D` (f64)
    Float(f64),
    /// `C` (single ASCII/Latin-1 byte char)
    Char(char),
    /// `S` or `H` (length-prefixed UTF-8 string)
    String(String),
    /// `[` ... `]`
    Array(Vec<UbValue>),
    /// `{` ... `}` preserving key order.
    Object(Vec<(String, UbValue)>),
    /// Already-encoded UBJSON bytes emitted verbatim during encoding.
    Raw(Vec<u8>),
}

impl UbValue {
    /// Returns object entries if this value is a [`UbValue::Object`].
    pub fn as_object(&self) -> Option<&[(String, UbValue)]> {
        match self {
            Self::Object(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    /// Looks up a key in an object value.
    pub fn get(&self, key: &str) -> Option<&UbValue> {
        self.as_object()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// Returns array items if this value is a [`UbValue::Array`].
    pub fn as_array(&self) -> Option<&[UbValue]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Returns string slice if this value is a [`UbValue::String`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns integer value if this value is a [`UbValue::Int`].
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// Returns numeric value as `f64` for both [`UbValue::Float`] and [`UbValue::Int`].
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(*v),
            Self::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    /// Returns boolean value if this value is a [`UbValue::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// Byte span of a single key/value pair inside a UBJSON object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectEntrySpan {
    /// Decoded key name.
    pub key: String,
    /// Offset where the key's length marker begins.
    pub key_start: usize,
    /// Offset where the value marker begins.
    pub value_start: usize,
    /// Exclusive end offset of the value.
    pub value_end: usize,
}

/// Byte span of a single item inside a UBJSON array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrayItemSpan {
    /// Offset where the item's value marker begins.
    pub start: usize,
    /// Exclusive end offset of the item.
    pub end: usize,
}

/// Byte spans of a UBJSON container (`{...}` or `[...]`) for surgical patching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerSpans {
    /// Object entries and the byte offset of the closing `}`.
    Object {
        /// Key/value spans in archive order.
        entries: Vec<ObjectEntrySpan>,
        /// Byte offset of closing `}`.
        close: usize,
    },
    /// Array item spans and the byte offset of the closing `]`.
    Array {
        /// Item spans in archive order.
        items: Vec<ArrayItemSpan>,
        /// Byte offset of closing `]`.
        close: usize,
    },
}

impl ContainerSpans {
    /// Returns the byte offset of the container's closing delimiter (`}` or `]`).
    pub fn close(&self) -> usize {
        match self {
            Self::Object { close, .. } | Self::Array { close, .. } => *close,
        }
    }
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8], pos: usize) -> Self {
        Self { buf, pos }
    }

    fn read_byte(&mut self) -> Result<u8> {
        let b = *self.buf.get(self.pos).ok_or_else(|| {
            FspError::validation(format!("ubjson: unexpected eof at offset {}", self.pos))
        })?;
        self.pos += 1;
        Ok(b)
    }

    fn peek_byte(&self) -> Result<u8> {
        self.buf.get(self.pos).copied().ok_or_else(|| {
            FspError::validation(format!("ubjson: unexpected eof at offset {}", self.pos))
        })
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(len).ok_or_else(|| {
            FspError::validation(format!("ubjson: length overflow at offset {}", self.pos))
        })?;
        let slice = self.buf.get(self.pos..end).ok_or_else(|| {
            FspError::validation(format!(
                "ubjson: truncated payload (need {len} bytes at offset {})",
                self.pos
            ))
        })?;
        self.pos = end;
        Ok(slice)
    }

    fn read_int(&mut self, marker: u8) -> Result<i64> {
        match marker {
            b'i' => Ok(i64::from(self.read_byte()? as i8)),
            b'U' => Ok(i64::from(self.read_byte()?)),
            b'I' => {
                let s = self.read_slice(2)?;
                Ok(i64::from(i16::from_be_bytes([s[0], s[1]])))
            }
            b'l' => {
                let s = self.read_slice(4)?;
                Ok(i64::from(i32::from_be_bytes([s[0], s[1], s[2], s[3]])))
            }
            b'L' => {
                let s = self.read_slice(8)?;
                Ok(i64::from_be_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            _ => Err(FspError::validation(format!(
                "ubjson: bad integer/length marker 0x{marker:02x} at offset {}",
                self.pos.saturating_sub(1)
            ))),
        }
    }

    fn read_len(&mut self) -> Result<usize> {
        let marker = self.read_byte()?;
        let n = self.read_int(marker)?;
        usize::try_from(n).map_err(|err| {
            FspError::validation(format!("ubjson: negative or oversized length {n}: {err}"))
        })
    }

    fn read_str(&mut self) -> Result<String> {
        let len = self.read_len()?;
        let bytes = self.read_slice(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|err| {
            FspError::validation(format!("ubjson: invalid utf-8 string: {err}")).with_source(err)
        })
    }

    fn read_value(&mut self) -> Result<UbValue> {
        loop {
            let marker = self.read_byte()?;
            if marker == b'N' {
                continue;
            }
            return self.read_value_with_marker(marker);
        }
    }

    fn read_value_with_marker(&mut self, marker: u8) -> Result<UbValue> {
        match marker {
            b'Z' => Ok(UbValue::Null),
            b'T' => Ok(UbValue::Bool(true)),
            b'F' => Ok(UbValue::Bool(false)),
            b'i' | b'U' | b'I' | b'l' | b'L' => Ok(UbValue::Int(self.read_int(marker)?)),
            b'd' => {
                let s = self.read_slice(4)?;
                let v = f32::from_be_bytes([s[0], s[1], s[2], s[3]]);
                Ok(UbValue::Float(f64::from(v)))
            }
            b'D' => {
                let s = self.read_slice(8)?;
                let v = f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]);
                Ok(UbValue::Float(v))
            }
            b'C' => Ok(UbValue::Char(char::from(self.read_byte()?))),
            b'S' | b'H' => Ok(UbValue::String(self.read_str()?)),
            b'[' => self.read_array(),
            b'{' => self.read_object(),
            _ => Err(FspError::validation(format!(
                "ubjson: unknown marker 0x{marker:02x} at offset {}",
                self.pos.saturating_sub(1)
            ))),
        }
    }

    fn read_array(&mut self) -> Result<UbValue> {
        let mut elem_type: Option<u8> = None;
        let mut count: Option<usize> = None;

        if self.peek_byte()? == b'$' {
            self.pos += 1;
            elem_type = Some(self.read_byte()?);
        }
        if self.peek_byte()? == b'#' {
            self.pos += 1;
            count = Some(self.read_len()?);
        }

        if let Some(n) = count {
            let mut items = Vec::with_capacity(n.min(4096));
            for _ in 0..n {
                let val = if let Some(ty) = elem_type {
                    self.read_value_with_marker(ty)?
                } else {
                    self.read_value()?
                };
                items.push(val);
            }
            return Ok(UbValue::Array(items));
        }

        if elem_type.is_some() {
            return Err(FspError::validation(
                "ubjson: typed array ($) requires count (#)",
            ));
        }

        let mut items = Vec::new();
        loop {
            let b = self.peek_byte()?;
            if b == b']' {
                self.pos += 1;
                return Ok(UbValue::Array(items));
            }
            if b == b'N' {
                self.pos += 1;
                continue;
            }
            items.push(self.read_value()?);
        }
    }

    fn read_object(&mut self) -> Result<UbValue> {
        let mut elem_type: Option<u8> = None;
        let mut count: Option<usize> = None;

        if self.peek_byte()? == b'$' {
            self.pos += 1;
            elem_type = Some(self.read_byte()?);
        }
        if self.peek_byte()? == b'#' {
            self.pos += 1;
            count = Some(self.read_len()?);
        }

        if let Some(n) = count {
            let mut entries = Vec::with_capacity(n.min(4096));
            for _ in 0..n {
                let key = self.read_str()?;
                let val = if let Some(ty) = elem_type {
                    self.read_value_with_marker(ty)?
                } else {
                    self.read_value()?
                };
                entries.push((key, val));
            }
            return Ok(UbValue::Object(entries));
        }

        if elem_type.is_some() {
            return Err(FspError::validation(
                "ubjson: typed object ($) requires count (#)",
            ));
        }

        let mut entries = Vec::new();
        loop {
            let b = self.peek_byte()?;
            if b == b'}' {
                self.pos += 1;
                return Ok(UbValue::Object(entries));
            }
            if b == b'N' {
                self.pos += 1;
                continue;
            }
            let key = self.read_str()?;
            let val = self.read_value()?;
            entries.push((key, val));
        }
    }

    fn skip_value(&mut self) -> Result<()> {
        let marker = self.read_byte()?;
        self.skip_value_with_marker(marker)
    }

    fn skip_value_with_marker(&mut self, marker: u8) -> Result<()> {
        match marker {
            b'N' => self.skip_value(),
            b'Z' | b'T' | b'F' => Ok(()),
            b'i' | b'U' | b'C' => {
                self.read_slice(1)?;
                Ok(())
            }
            b'I' => {
                self.read_slice(2)?;
                Ok(())
            }
            b'l' | b'd' => {
                self.read_slice(4)?;
                Ok(())
            }
            b'L' | b'D' => {
                self.read_slice(8)?;
                Ok(())
            }
            b'S' | b'H' => {
                let len = self.read_len()?;
                self.read_slice(len)?;
                Ok(())
            }
            b'[' | b'{' => {
                let start = self.pos - 1;
                let spans = spans_at(self.buf, start)?;
                self.pos = spans.close() + 1;
                Ok(())
            }
            _ => Err(FspError::validation(format!(
                "ubjson: unknown marker 0x{marker:02x} at offset {}",
                self.pos.saturating_sub(1)
            ))),
        }
    }
}

/// Decodes a UBJSON payload into a [`UbValue`].
pub fn decode(bytes: &[u8]) -> Result<UbValue> {
    let mut cursor = Cursor::new(bytes, 0);
    cursor.read_value()
}

/// Scans the immediate child byte spans of a UBJSON object (`{`) or array (`[`) at offset `at`.
///
/// Enables surgical patching of a single key/item while leaving all surrounding bytes untouched.
pub fn spans_at(bytes: &[u8], at: usize) -> Result<ContainerSpans> {
    let mut cursor = Cursor::new(bytes, at);
    let open = cursor.read_byte()?;
    match open {
        b'{' => {
            let mut entries = Vec::new();
            loop {
                let b = cursor.peek_byte()?;
                if b == b'}' {
                    return Ok(ContainerSpans::Object {
                        entries,
                        close: cursor.pos,
                    });
                }
                if b == b'N' {
                    cursor.pos += 1;
                    continue;
                }
                let key_start = cursor.pos;
                let key = cursor.read_str()?;
                let value_start = cursor.pos;
                cursor.skip_value()?;
                let value_end = cursor.pos;
                entries.push(ObjectEntrySpan {
                    key,
                    key_start,
                    value_start,
                    value_end,
                });
            }
        }
        b'[' => {
            let mut items = Vec::new();
            loop {
                let b = cursor.peek_byte()?;
                if b == b']' {
                    return Ok(ContainerSpans::Array {
                        items,
                        close: cursor.pos,
                    });
                }
                if b == b'N' {
                    cursor.pos += 1;
                    continue;
                }
                let start = cursor.pos;
                cursor.skip_value()?;
                let end = cursor.pos;
                items.push(ArrayItemSpan { start, end });
            }
        }
        _ => Err(FspError::validation(format!(
            "ubjson: expected object '{{' or array '[' at offset {at}, found 0x{open:02x}"
        ))),
    }
}

/// Splices `replacement` into `bytes[start..end]`, leaving all other bytes unchanged.
pub fn patch_span(bytes: &[u8], start: usize, end: usize, replacement: &[u8]) -> Result<Vec<u8>> {
    if start > end || end > bytes.len() {
        return Err(FspError::validation(format!(
            "ubjson: invalid patch span {start}..{end} for buffer of length {}",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(bytes.len() - (end - start) + replacement.len());
    out.extend_from_slice(&bytes[..start]);
    out.extend_from_slice(replacement);
    out.extend_from_slice(&bytes[end..]);
    Ok(out)
}

/// Encodes a [`UbValue`] in Studio Pro's UBJSON style.
///
/// Any numeric value stored under an object key listed in `float_keys` (such as `"start"`,
/// `"value"`, `"length"`, `"velocity"`) is encoded as big-endian float64 (`D`), even if it
/// is an integer.
pub fn encode(value: &UbValue, float_keys: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_value(value, float_keys, false, &mut out);
    out
}

fn push_len(len: usize, out: &mut Vec<u8>) {
    if let Ok(n) = i8::try_from(len) {
        out.push(b'i');
        out.push(n as u8);
    } else if let Ok(n) = u8::try_from(len) {
        out.push(b'U');
        out.push(n);
    } else if let Ok(n) = i16::try_from(len) {
        out.push(b'I');
        out.extend_from_slice(&n.to_be_bytes());
    } else if let Ok(n) = i32::try_from(len) {
        out.push(b'l');
        out.extend_from_slice(&n.to_be_bytes());
    } else {
        out.push(b'L');
        out.extend_from_slice(&(len as i64).to_be_bytes());
    }
}

fn push_text(s: &str, out: &mut Vec<u8>) {
    let bytes = s.as_bytes();
    push_len(bytes.len(), out);
    out.extend_from_slice(bytes);
}

fn push_float64(v: f64, out: &mut Vec<u8>) {
    out.push(b'D');
    out.extend_from_slice(&v.to_be_bytes());
}

fn push_int(n: i64, out: &mut Vec<u8>) {
    if let Ok(v) = i8::try_from(n) {
        out.push(b'i');
        out.push(v as u8);
    } else if let Ok(v) = u8::try_from(n) {
        out.push(b'U');
        out.push(v);
    } else if let Ok(v) = i16::try_from(n) {
        out.push(b'I');
        out.extend_from_slice(&v.to_be_bytes());
    } else if let Ok(v) = i32::try_from(n) {
        out.push(b'l');
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        out.push(b'L');
        out.extend_from_slice(&n.to_be_bytes());
    }
}

fn encode_value(value: &UbValue, float_keys: &[&str], force_float: bool, out: &mut Vec<u8>) {
    match value {
        UbValue::Null => out.push(b'Z'),
        UbValue::Bool(true) => out.push(b'T'),
        UbValue::Bool(false) => out.push(b'F'),
        UbValue::Int(n) => {
            if force_float {
                push_float64(*n as f64, out);
            } else {
                push_int(*n, out);
            }
        }
        UbValue::Float(v) => push_float64(*v, out),
        UbValue::Char(c) => {
            if c.is_ascii() {
                out.push(b'C');
                out.push(*c as u8);
            } else {
                let mut buf = [0u8; 4];
                out.push(b'S');
                push_text(c.encode_utf8(&mut buf), out);
            }
        }
        UbValue::String(s) => {
            out.push(b'S');
            push_text(s, out);
        }
        UbValue::Array(items) => {
            out.push(b'[');
            for item in items {
                encode_value(item, float_keys, false, out);
            }
            out.push(b']');
        }
        UbValue::Object(entries) => {
            out.push(b'{');
            for (k, v) in entries {
                push_text(k, out);
                let as_float = float_keys.contains(&k.as_str());
                encode_value(v, float_keys, as_float, out);
            }
            out.push(b'}');
        }
        UbValue::Raw(raw) => out.extend_from_slice(raw),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::{Just, Strategy, any, prop, prop_assert_eq, prop_oneof, proptest};

    use super::{ContainerSpans, UbValue, decode, encode, patch_span, spans_at};

    fn arb_ub_value() -> impl Strategy<Value = UbValue> {
        let leaf = prop_oneof![
            Just(UbValue::Null),
            any::<bool>().prop_map(UbValue::Bool),
            any::<i64>().prop_map(UbValue::Int),
            (-1e12_f64..1e12_f64).prop_map(UbValue::Float),
            "[a-zA-Z0-9_ /.-]{0,24}".prop_map(UbValue::String),
        ];

        leaf.prop_recursive(3, 32, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..6).prop_map(UbValue::Array),
                prop::collection::vec(("[a-zA-Z_][a-zA-Z0-9_]{0,12}", inner), 0..6)
                    .prop_map(UbValue::Object),
            ]
        })
    }

    proptest! {
        #[test]
        fn ubjson_round_trip(val in arb_ub_value()) {
            let bytes = encode(&val, &[]);
            let decoded = decode(&bytes).unwrap();
            prop_assert_eq!(decoded, val);
        }
    }

    #[test]
    fn float_keys_forces_float64_marker_for_integers() {
        let obj = UbValue::Object(vec![
            ("start".to_owned(), UbValue::Int(1)),
            ("value".to_owned(), UbValue::Int(0)),
            ("stepcount".to_owned(), UbValue::Int(128)),
        ]);
        let bytes = encode(&obj, &["start", "value"]);
        let spans = spans_at(&bytes, 0).unwrap();
        let ContainerSpans::Object { entries, .. } = spans else {
            panic!("expected object spans");
        };
        assert_eq!(bytes[entries[0].value_start], b'D');
        assert_eq!(bytes[entries[1].value_start], b'D');
        assert_eq!(bytes[entries[2].value_start], b'U');
        assert_eq!(bytes[entries[2].value_start + 1], 128);
    }

    #[test]
    fn surgical_patch_preserves_surrounding_bytes() {
        let doc = UbValue::Object(vec![
            ("timeFormat".to_owned(), UbValue::Int(2)),
            (
                "events".to_owned(),
                UbValue::Array(vec![UbValue::Object(vec![
                    ("pitch".to_owned(), UbValue::Int(60)),
                    ("start".to_owned(), UbValue::Float(0.5)),
                ])]),
            ),
            ("bipolar".to_owned(), UbValue::Int(1)),
        ]);
        let original = encode(&doc, &["start", "value"]);
        let ContainerSpans::Object { entries, .. } = spans_at(&original, 0).unwrap() else {
            panic!("expected object");
        };
        let events_span = entries.iter().find(|e| e.key == "events").unwrap();
        let replacement = encode(&UbValue::Array(vec![]), &[]);
        let patched = patch_span(
            &original,
            events_span.value_start,
            events_span.value_end,
            &replacement,
        )
        .unwrap();

        assert_eq!(
            &patched[..events_span.value_start],
            &original[..events_span.value_start]
        );
        assert_eq!(
            &patched[events_span.value_start + replacement.len()..],
            &original[events_span.value_end..]
        );

        let decoded = decode(&patched).unwrap();
        assert_eq!(decoded.get("timeFormat").and_then(UbValue::as_i64), Some(2));
        assert_eq!(
            decoded
                .get("events")
                .and_then(UbValue::as_array)
                .map(<[UbValue]>::len),
            Some(0)
        );
        assert_eq!(decoded.get("bipolar").and_then(UbValue::as_i64), Some(1));
    }

    #[test]
    fn rejects_truncated_input_without_panicking() {
        assert!(decode(&[]).is_err());
        assert!(decode(b"{i\x05abc").is_err());
        assert!(decode(b"[D\x01\x02").is_err());
    }
}
