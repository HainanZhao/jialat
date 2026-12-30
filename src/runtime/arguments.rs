// Stream flat record arguments into the same typed columns as repo.json.
// An unsupported shape or any decoder error goes through the original
// decoder before the first effect, preserving its diagnostics and ordering.
use super::{typed, Data, Item, Program, Rows, Ty};
use crate::{json::Unique, privacy};
use serde::de::{Deserializer, Error, MapAccess, Visitor};
use std::{fmt, rc::Rc};

pub(super) fn columns(program: &Program, item: &Item, text: &str) -> Option<Vec<Data>> {
    if !item
        .params
        .iter()
        .any(|(_, ty)| matches!(ty,Ty::List(t) if matches!(t.as_ref(),Ty::Record(_))))
    {
        return None;
    }
    // Two scalar arguments can themselves be the name and value of a
    // credential. Keep that object together for the general privacy check.
    if item
        .params
        .iter()
        .filter(|(_, ty)| !matches!(ty, Ty::List(_) | Ty::Array | Ty::Map(..)))
        .count()
        > 1
    {
        return None;
    }
    let mut decoder = serde_json::Deserializer::from_str(text);
    let values = (&mut decoder)
        .deserialize_map(Arguments(program, item))
        .ok()?;
    decoder.end().ok()?;
    Some(values)
}

struct Arguments<'a>(&'a Program, &'a Item);

impl<'de> Visitor<'de> for Arguments<'_> {
    type Value = Vec<Data>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("typed task arguments")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Self(program, item) = self;
        let mut inputs = vec![None; item.params.len()];
        while let Some(name) = map.next_key::<String>()? {
            let Some(index) = item.params.iter().position(|(k, _)| *k == name) else {
                return Err(A::Error::custom("unknown argument"));
            };
            if inputs[index].is_some() {
                return Err(A::Error::custom("duplicate JSON key"));
            }
            privacy::value(&serde_json::json!({&name:null})).map_err(A::Error::custom)?;
            let ty = &item.params[index].1;
            let fields = match ty {
                Ty::List(inner) => match inner.as_ref() {
                    Ty::Record(n) if n != "Run" => program.records.get(n),
                    _ => None,
                },
                _ => None,
            };
            let value = if let Some(seed) = fields.and_then(Rows::argument_seed) {
                let rows = map.next_value_seed(seed)?;
                Data::Table(Rc::new(rows))
            } else {
                let Unique(v) = map.next_value()?;
                privacy::value(&v).map_err(A::Error::custom)?;
                typed(program, ty, v, &name).map_err(A::Error::custom)?
            };
            inputs[index] = Some(value);
        }
        // Let the general path handle defaults and missing argument errors.
        inputs
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| A::Error::custom("missing argument"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, runtime, syntax};

    #[test]
    fn streaming_checks_the_entire_argument_record_even_when_keys_repeat() {
        let mut program = syntax::parse(
            "type Row = { property:string, value:string, n:int }\ntask rows(xs: Row[]) { return xs.count() }",
            false
        ).unwrap();
        check::builtins(&mut program.records).unwrap();
        let (entry, _, _) = check::check(&program).unwrap();
        for (key, value, n) in [
            ("ordinary", "masked@example.invalid", 1),
            ("DB_PASSWORD", "synthetic-private-marker", 2),
            ("ordinary", "ok", 4111111111111111i64),
        ] {
            let args = serde_json::json!({"xs":[
                {"property":"ordinary","value":"ok","n":1},
                {"property":key,"value":value,"n":n}
            ]})
            .to_string();
            assert!(columns(&program, entry, &args).is_none());
            assert!(runtime::arguments(&program, entry, &args).is_err());
        }
    }

    #[test]
    fn streaming_record_arguments_handle_field_order_and_mixed_parameters() {
        let mut program = syntax::parse(
            r#"
            type Sample = { value:int, keep:bool = true }
            task run(rows:Sample[], name:string, ids:int[]) {
                return {rows, name, ids}
            }"#,
            false,
        )
        .unwrap();
        check::builtins(&mut program.records).unwrap();
        let (entry, _, _) = check::check(&program).unwrap();
        let args = r#"{"ids":[2],"name":"hello","rows":[{"value":-1},{"keep":false,"value":8}]}"#;
        let values = columns(&program, entry, args).unwrap();
        assert!(matches!(values[0], Data::Table(_)));
        assert!(matches!(values[2], Data::Packed(_)));
        assert_eq!(
            values[0].clone().value(),
            serde_json::json!([{"value":-1,"keep":true},{"value":8,"keep":false}])
        );
        assert_eq!(values[1].clone().value(), "hello");
        assert_eq!(values[2].clone().value(), serde_json::json!([2]));
    }

    #[test]
    fn invalid_or_private_rows_never_bypass_existing_checks() {
        let mut program = syntax::parse(
            r#"
            type Sample = { name:string, count:int }
            task run(rows:Sample[]) { return rows.count() }
        "#,
            false,
        )
        .unwrap();
        check::builtins(&mut program.records).unwrap();
        let (entry, _, _) = check::check(&program).unwrap();
        for (args, reason) in [
            (
                r#"{"rows":[{"name":"a","count":1,"co\u0075nt":2}]}"#,
                "duplicate JSON key",
            ),
            (r#"{"rows":[],"r\u006fws":[]}"#, "duplicate JSON key"),
            (
                r#"{"rows":[{"name":"a","count":true}]}"#,
                "rows[0].count: expected int",
            ),
            (r#"{"rows":[{"name":"a"}]}"#, "rows[0].count: missing field"),
            (
                r#"{"rows":[{"name":"a","count":1,"other":2}]}"#,
                "unknown field",
            ),
            (r#"{"rows":[]} false"#, "trailing characters"),
            (
                r#"{"rows":[{"name":"test\u0040example.invalid","count":1}]}"#,
                "sensitive data blocked",
            ),
            (
                r#"{"rows":[{"name":"a","count":4111111111111111}]}"#,
                "sensitive data blocked",
            ),
        ] {
            assert!(columns(&program, entry, args).is_none());
            let error = runtime::arguments(&program, entry, args)
                .err()
                .expect("must reject");
            assert!(error.to_string().contains(reason), "{error}");
        }
    }
}
