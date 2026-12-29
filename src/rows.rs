// Flat record arrays share one schema. Decode keys directly into column
// positions and keep cells contiguous until a full JSON value is requested.
use crate::syntax::{Fields, Ty};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::fmt;

pub struct Rows {
    keys: Vec<String>,
    cells: Vec<Value>,
}
impl Rows {
    pub fn len(&self) -> usize {
        self.cells.len() / self.keys.len()
    }
    pub fn column(&self, key: &str) -> usize {
        self.keys
            .binary_search_by(|s| s.as_str().cmp(key))
            .expect("checked column")
    }
    pub fn cell(&self, row: usize, column: usize) -> &Value {
        &self.cells[row * self.keys.len() + column]
    }
    pub fn object(&self, row: usize) -> Value {
        let width = self.keys.len();
        let slice = &self.cells[row * width..(row + 1) * width];
        Value::Object(
            self.keys
                .iter()
                .cloned()
                .zip(slice.iter().cloned())
                .collect(),
        )
    }
    pub fn decode(fields: &Fields, text: &str) -> Option<serde_json::Result<Self>> {
        if fields.is_empty()
            || !fields
                .values()
                .all(|(t, _)| matches!(t, Ty::Int | Ty::Float | Ty::String | Ty::Bool))
        {
            return None;
        }
        let mut decoder = serde_json::Deserializer::from_str(text);
        Some(
            (&mut decoder)
                .deserialize_seq(Table(fields))
                .and_then(|rows| {
                    decoder.end()?;
                    Ok(rows)
                }),
        )
    }
}
struct Table<'a>(&'a Fields);
impl<'de> Visitor<'de> for Table<'_> {
    type Value = Rows;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("record array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Rows, A::Error> {
        let mut rows = Rows {
            keys: self.0.keys().cloned().collect(),
            cells: vec![],
        };
        let mut slots = vec![None; rows.keys.len()];
        while seq
            .next_element_seed(Row {
                keys: &rows.keys,
                slots: &mut slots,
                index: rows.len(),
            })?
            .is_some()
        {
            for (slot, (key, (ty, default))) in slots.iter_mut().zip(self.0) {
                let mut value = slot.take().or_else(|| default.clone()).ok_or_else(|| {
                    A::Error::custom(format_args!("$[{}].{key}: missing field", rows.len()))
                })?;
                let valid = match ty {
                    Ty::String => value.is_string(),
                    Ty::Bool => value.is_boolean(),
                    Ty::Int => value.is_i64(),
                    Ty::Float => {
                        if let Some(n) = value.as_f64() {
                            value = Value::from(n);
                            true
                        } else {
                            false
                        }
                    }
                    _ => unreachable!(),
                };
                if !valid {
                    return Err(A::Error::custom(format_args!(
                        "$[{}].{key}: expected {}",
                        rows.len(),
                        ty.name()
                    )));
                }
                rows.cells.push(value);
            }
        }
        Ok(rows)
    }
}
struct Row<'a> {
    keys: &'a [String],
    slots: &'a mut [Option<Value>],
    index: usize,
}
impl<'de> DeserializeSeed<'de> for Row<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Row<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "record at $[{}]", self.index)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(col) = map.next_key_seed(Column(self.keys, self.index))? {
            if self.slots[col].is_some() {
                return Err(A::Error::custom(format_args!(
                    "$[{}]: duplicate JSON key",
                    self.index
                )));
            }
            self.slots[col] = Some(map.next_value()?);
        }
        Ok(())
    }
}
struct Column<'a>(&'a [String], usize);
impl<'de> DeserializeSeed<'de> for Column<'_> {
    type Value = usize;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<usize, D::Error> {
        d.deserialize_str(self)
    }
}
impl Visitor<'_> for Column<'_> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("record field")
    }
    fn visit_str<E: Error>(self, key: &str) -> Result<usize, E> {
        self.0
            .binary_search_by(|s| s.as_str().cmp(key))
            .map_err(|_| E::custom(format_args!("$[{}].{key}: unknown field", self.1)))
    }
}
