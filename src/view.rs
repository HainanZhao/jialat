use serde_json::{json, Value};

// Move fields that rarely change into a group header. Group only adjacent
// rows so duplicate records and their original order survive reconstruction.
fn table(rows: &[Value]) -> Option<Value> {
    if rows.len() < 2 {
        return None;
    }
    let first = rows[0].as_object()?;
    if first.is_empty()
        || !rows.iter().all(|r| {
            r.as_object().is_some_and(|row| {
                row.keys().eq(first.keys()) && row.values().all(|v| !v.is_array() && !v.is_object())
            })
        })
    {
        return None;
    }
    let (shared, columns): (Vec<_>, Vec<_>) = first.keys().partition(|k| {
        let changes = rows.windows(2).filter(|w| w[0][*k] != w[1][*k]).count();
        changes < rows.len() / 3 || changes == 0
    });
    let project = |row: &Value| Value::Array(columns.iter().map(|k| row[*k].clone()).collect());
    if shared.is_empty() {
        return Some(
            json!({"columns":columns,"rows":rows.iter().map(project).collect::<Vec<_>>()}),
        );
    }
    let mut groups = vec![];
    let mut remaining = rows;
    while let Some(head) = remaining.first() {
        let count = remaining
            .iter()
            .take_while(|r| shared.iter().all(|k| r[*k] == head[*k]))
            .count();
        let fields = Value::Object(
            shared
                .iter()
                .map(|k| ((*k).clone(), head[*k].clone()))
                .collect(),
        );
        let items: Vec<_> = remaining[..count].iter().map(project).collect();
        groups.push(json!({"fields":fields,"rows":items}));
        remaining = &remaining[count..];
    }
    Some(json!({"columns":columns,"groups":groups}))
}

// Compare the complete compact form before imposing a row preview. A
// successful compact rendering never changes a value inside the task.
pub fn compact(rows: &[Value], budget: usize) -> Option<Value> {
    let encoded = table(rows)?;
    let size = serde_json::to_vec(&encoded).ok()?.len();
    if size <= budget && size < serde_json::to_vec(rows).ok()?.len() {
        Some(encoded)
    } else {
        None
    }
}
