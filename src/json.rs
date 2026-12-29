// Reject ambiguous objects at the boundary. Deserializing straight into
// serde_json::Value would discard earlier occurrences before validation.
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

pub fn parse(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice::<Unique>(bytes).map(|item| item.0)
}

pub(crate) struct Unique(pub(crate) Value);
struct JsonVisitor;

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonVisitor).map(Unique)
    }
}

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with unique object keys")
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        if !v.is_finite() {
            return Err(E::custom("non-finite JSON number"));
        }
        Ok(v.into())
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut values: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Unique(item)) = values.next_element()? {
            items.push(item)
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut values: A) -> Result<Value, A::Error> {
        let mut items = Map::new();
        while let Some(key) = values.next_key::<String>()? {
            if items.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON key"));
            }
            items.insert(key, values.next_value::<Unique>()?.0);
        }
        Ok(Value::Object(items))
    }
}

// Stop serialization as soon as the encoded answer exceeds its byte budget.
// Keep incomplete data private even when a single field is much too large.
pub fn bounded<T: serde::Serialize + ?Sized>(value: &T, limit: usize) -> anyhow::Result<String> {
    struct Buffer {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl std::io::Write for Buffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if buf.len() > self.limit - self.bytes.len() {
                return Err(std::io::Error::other(format!(
                    "output exceeds {} bytes",
                    self.limit
                )));
            }
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut buffer = Buffer {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut buffer, value)?;
    Ok(String::from_utf8(buffer.bytes)?)
}

// A dry run charges exactly the bytes the JSON writer would emit, without
// allocating a throwaway serialized copy of every candidate output.
pub fn fits<T: serde::Serialize + ?Sized>(value: &T, limit: usize) -> bool {
    struct Remaining(usize);
    impl std::io::Write for Remaining {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(std::io::ErrorKind::WriteZero)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Remaining(limit), value).is_ok()
}

#[cfg(test)]
#[test]
fn sizing_matches_bounded_writer() {
    let value = serde_json::json!({"escaped":"π\n\\\"","n":[-10000,1000,true,null]});
    for limit in 0..=100 {
        assert_eq!(fits(&value, limit), bounded(&value, limit).is_ok());
    }
}
