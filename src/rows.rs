// A flat record owns a separate homogeneous buffer for every field. The
// storage type is selected by the checked schema, including for empty input.
use crate::syntax::{Fields, Ty};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{cell::OnceCell, fmt, rc::Rc};

// Preserve the input snapshot while storing only matching positions. A
// second filter indexes the very same source, without chaining views.
pub struct SelectedLines {
    source: Rc<Value>,
    indices: Vec<usize>,
    materialized: OnceCell<Value>,
}

impl SelectedLines {
    pub(crate) fn new(source: Rc<Value>, indices: Vec<usize>) -> Self {
        Self {
            source,
            indices,
            materialized: OnceCell::new(),
        }
    }
    pub(crate) fn subset(&self, mut indices: Vec<usize>) -> Self {
        for i in &mut indices {
            *i = self.indices[*i];
        }
        Self::new(self.source.clone(), indices)
    }
    pub(crate) fn slice(&self, range: std::ops::Range<usize>) -> Self {
        Self::new(self.source.clone(), self.indices[range].to_vec())
    }
    pub(crate) fn len(&self) -> usize {
        self.indices.len()
    }
    pub(crate) fn get(&self, index: usize) -> &Value {
        &self.source[self.indices[index]]
    }
    pub(crate) fn prefix(&self, count: usize) -> Value {
        Value::Array(
            self.indices[..count]
                .iter()
                .map(|&i| self.source[i].clone())
                .collect(),
        )
    }
    pub(crate) fn as_value(&self) -> &Value {
        self.materialized.get_or_init(|| self.prefix(self.len()))
    }
}

#[derive(Clone)]
pub enum Column {
    Int(Vec<i64>),
    Bool(Vec<u8>),
    Float(Vec<f64>),
    Text(Vec<String>),
}

impl Column {
    pub(crate) fn slice(&self, range: std::ops::Range<usize>) -> Self {
        match self {
            Self::Int(xs) => Self::Int(xs[range].to_vec()),
            Self::Bool(xs) => Self::Bool(xs[range].to_vec()),
            Self::Float(xs) => Self::Float(xs[range].to_vec()),
            Self::Text(xs) => Self::Text(xs[range].to_vec()),
        }
    }
    pub fn new(ty: &Ty, capacity: usize) -> Option<Self> {
        Some(match ty {
            Ty::Int => Self::Int(Vec::with_capacity(capacity)),
            Ty::Bool => Self::Bool(Vec::with_capacity(capacity)),
            Ty::Float => Self::Float(Vec::with_capacity(capacity)),
            Ty::String => Self::Text(Vec::with_capacity(capacity)),
            _ => return None,
        })
    }
    pub fn len(&self) -> usize {
        match self {
            Self::Int(xs) => xs.len(),
            Self::Bool(xs) => xs.len(),
            Self::Float(xs) => xs.len(),
            Self::Text(xs) => xs.len(),
        }
    }
    pub fn get(&self, i: usize) -> Value {
        match self {
            Self::Int(xs) => xs[i].into(),
            Self::Bool(xs) => (xs[i] != 0).into(),
            Self::Float(xs) => xs[i].into(),
            Self::Text(xs) => xs[i].clone().into(),
        }
    }
    pub(crate) fn empty_like(&self) -> Self {
        match self {
            Self::Int(_) => Self::Int(Vec::new()),
            Self::Bool(_) => Self::Bool(Vec::new()),
            Self::Float(_) => Self::Float(Vec::new()),
            Self::Text(_) => Self::Text(Vec::new()),
        }
    }
    pub fn accepts(&self, value: &Value) -> bool {
        match self {
            Self::Int(_) => value.is_i64(),
            Self::Bool(_) => value.is_boolean(),
            Self::Float(_) => value.is_f64(),
            Self::Text(_) => value.is_string(),
        }
    }
    pub fn push(&mut self, value: Value) -> Option<()> {
        match self {
            Self::Int(xs) => xs.push(value.as_i64()?),
            Self::Bool(xs) => xs.push(value.as_bool()? as u8),
            Self::Float(xs) => xs.push(value.as_f64()?),
            Self::Text(xs) => {
                let Value::String(s) = value else { return None };
                xs.push(s);
            }
        }
        Some(())
    }
}

#[derive(Clone)]
pub struct Rows {
    keys: Vec<String>,
    columns: Vec<Column>,
}
impl Rows {
    pub(crate) fn slice(&self, range: std::ops::Range<usize>) -> Self {
        Self {
            keys: self.keys.clone(),
            columns: self
                .columns
                .iter()
                .map(|c| c.slice(range.clone()))
                .collect(),
        }
    }
    pub(crate) fn new(fields: &Fields, capacity: usize) -> Option<Self> {
        if fields.is_empty() {
            return None;
        }
        let columns = fields
            .values()
            .map(|(ty, _)| Column::new(ty, capacity))
            .collect::<Option<_>>()?;
        Some(Self {
            keys: fields.keys().cloned().collect(),
            columns,
        })
    }
    pub fn len(&self) -> usize {
        self.columns[0].len()
    }
    pub fn column(&self, key: &str) -> usize {
        self.keys
            .binary_search_by(|s| s.as_str().cmp(key))
            .expect("checked column")
    }
    pub fn data(&self, index: usize) -> &Column {
        &self.columns[index]
    }
    pub(crate) fn empty_like(&self) -> Self {
        Self {
            keys: self.keys.clone(),
            columns: self.columns.iter().map(Column::empty_like).collect(),
        }
    }

    // The checker requires identical declared record types. A row copied
    // from the same array still refers to the snapshot before the write.
    pub(crate) fn append_rows(&mut self, source: &Self, indices: &[usize]) {
        debug_assert_eq!(self.keys, source.keys);
        for (dest, src) in self.columns.iter_mut().zip(&source.columns) {
            match (dest, src) {
                (Column::Int(d), Column::Int(s)) => d.extend(indices.iter().map(|&i| s[i])),
                (Column::Float(d), Column::Float(s)) => d.extend(indices.iter().map(|&i| s[i])),
                (Column::Bool(d), Column::Bool(s)) => d.extend(indices.iter().map(|&i| s[i])),
                (Column::Text(d), Column::Text(s)) => {
                    d.extend(indices.iter().map(|&i| s[i].clone()))
                }
                _ => unreachable!("checked row column"),
            }
        }
    }

    pub(crate) fn accepts(&self, value: &Value) -> bool {
        value.as_object().is_some_and(|obj| {
            obj.len() == self.keys.len()
                && self
                    .keys
                    .iter()
                    .zip(&self.columns)
                    .all(|(k, col)| obj.get(k).is_some_and(|v| col.accepts(v)))
        })
    }

    pub(crate) fn append_object(&mut self, mut value: Value) {
        for (key, col) in self.keys.iter().zip(&mut self.columns) {
            col.push(value[key].take()).expect("checked row field");
        }
    }

    pub fn object(&self, row: usize) -> Value {
        Value::Object(
            self.keys
                .iter()
                .cloned()
                .zip(self.columns.iter().map(|c| c.get(row)))
                .collect(),
        )
    }
    pub fn from_validated(fields: &Fields, values: &mut [Value]) -> Option<Self> {
        let mut rows = Self::new(fields, values.len())?;
        for value in values {
            let obj = value.as_object_mut().expect("validated record");
            for (key, col) in rows.keys.iter().zip(&mut rows.columns) {
                col.push(obj.get_mut(key).expect("validated field").take())
                    .expect("validated scalar");
            }
        }
        Some(rows)
    }
    // Closed schemas have the same keys in every row. Validate them once,
    // then inspect decoded scalars including defaults before projection.
    pub(crate) fn screen_records(&mut self) -> anyhow::Result<()> {
        use crate::privacy;
        if self.len() == 0 {
            return Ok(());
        }
        let shape = Value::Object(self.keys.iter().map(|k| (k.clone(), Value::Null)).collect());
        privacy::value(&shape)?;
        for col in &self.columns {
            if let Column::Text(values) = col {
                let mut previous = None;
                for value in values {
                    if previous != Some(value) {
                        privacy::text(value)?;
                        previous = Some(value);
                    }
                }
            } else {
                for i in 0..col.len() {
                    privacy::value(&col.get(i))?;
                }
            }
        }
        self.screen_pairs()
    }
    // A cell may name its sibling. Keep such rows together, reusing a
    // single object and moving strings without copying their bytes.
    fn screen_pairs(&mut self) -> anyhow::Result<()> {
        if !crate::privacy::may_have_pairs(&self.keys)
            || !self.columns.iter().any(|c| matches!(c, Column::Text(_)))
        {
            return Ok(());
        }
        let mut record =
            Value::Object(self.keys.iter().map(|k| (k.clone(), Value::Null)).collect());
        for i in 0..self.len() {
            for (key, col) in self.keys.iter().zip(&mut self.columns) {
                record[key] = match col {
                    Column::Text(strings) => Value::String(std::mem::take(&mut strings[i])),
                    _ => col.get(i),
                };
            }
            crate::privacy::checked_record_pairs(&record)?;
            for (key, col) in self.keys.iter().zip(&mut self.columns) {
                if let Column::Text(strings) = col {
                    let Value::String(s) = record[key].take() else {
                        unreachable!()
                    };
                    strings[i] = s;
                }
            }
        }
        Ok(())
    }
    pub fn argument_seed(
        fields: &Fields,
    ) -> Option<impl for<'de> DeserializeSeed<'de, Value = Self> + '_> {
        let rows = Self::new(fields, 0)?;
        // Every key must match this fixed schema. Check keys once and
        // check each decoded value before any numeric conversion.
        let shape = Value::Object(rows.keys.iter().map(|k| (k.clone(), Value::Null)).collect());
        crate::privacy::value(&shape).ok()?;
        Some(Table(fields, rows, true))
    }

    pub fn decode(fields: &Fields, text: &str) -> Option<serde_json::Result<Self>> {
        let rows = Self::new(fields, 0)?;
        let mut decoder = serde_json::Deserializer::from_str(text);
        Some(
            (&mut decoder)
                .deserialize_seq(Table(fields, rows, false))
                .and_then(|rows| {
                    decoder.end()?;
                    Ok(rows)
                }),
        )
    }
}
struct Table<'a>(&'a Fields, Rows, bool);

#[cfg(test)]
#[test]
fn screened_columns_match_the_generic_record_checker() {
    use serde_json::json;
    let compare = |mut rows: Rows| {
        let values = Value::Array((0..rows.len()).map(|i| rows.object(i)).collect());
        let expected = crate::privacy::value(&values).is_ok();
        assert_eq!(rows.screen_records().is_ok(), expected, "{:?}", rows.keys);
        if expected {
            for i in 0..rows.len() {
                assert_eq!(rows.object(i), values[i]);
            }
        }
    };
    for key in ["attempts", "apiKey"] {
        for n in [3, 4_111_111_111_111_111i64] {
            compare(Rows {
                keys: vec![key.into()],
                columns: vec![Column::Int(vec![1, n])],
            });
        }
    }
    for key in ["name", "property", "env", "status"] {
        for field in [
            "value",
            "configValue",
            "content",
            "data",
            "text",
            "default",
            "val",
            "unrelated",
        ] {
            let fields = Fields::from([
                (key.to_owned(), (Ty::String, None)),
                (field.to_owned(), (Ty::String, None)),
            ]);
            for label in ["ordinary", "API_KEY"] {
                let data = json!([{(key):"ordinary",(field):"marker45"},
                                  {(key):label,(field):"marker45"}]);
                compare(Rows::decode(&fields, &data.to_string()).unwrap().unwrap());
            }
        }
    }
}
impl<'de> DeserializeSeed<'de> for Table<'_> {
    type Value = Rows;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Rows, D::Error> {
        d.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for Table<'_> {
    type Value = Rows;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("record array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Rows, A::Error> {
        let mut rows = self.1;
        let mut slots = vec![None; rows.keys.len()];
        while seq
            .next_element_seed(Row {
                keys: &rows.keys,
                slots: &mut slots,
                index: rows.len(),
            })?
            .is_some()
        {
            let index = rows.len();
            for ((slot, col), (key, (ty, default))) in
                slots.iter_mut().zip(&mut rows.columns).zip(self.0)
            {
                let value = slot.take().or_else(|| default.clone()).ok_or_else(|| {
                    A::Error::custom(format_args!("$[{index}].{key}: missing field"))
                })?;
                if self.2 {
                    crate::privacy::value(&value).map_err(A::Error::custom)?;
                }
                col.push(value).ok_or_else(|| {
                    A::Error::custom(format_args!("$[{index}].{key}: expected {}", ty.name()))
                })?;
            }
        }
        if self.2 {
            rows.screen_pairs().map_err(A::Error::custom)?;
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
        while let Some(col) = map.next_key_seed(FieldIndex(self.keys, self.index))? {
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
struct FieldIndex<'a>(&'a [String], usize);
impl<'de> DeserializeSeed<'de> for FieldIndex<'_> {
    type Value = usize;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<usize, D::Error> {
        d.deserialize_str(self)
    }
}
impl Visitor<'_> for FieldIndex<'_> {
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
