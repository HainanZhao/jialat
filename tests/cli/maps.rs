use super::{invoke, Workspace};
use serde_json::json;

#[test]
fn maps_group_records_and_lookup_missing_owners() {
    let src = r#"type Job = { name: string, owner: string }
    task tally(jobs: Job[], owners: Map<string, string>) {
        let totals: Map<string, int> = {}
        for job in jobs {
            let team = owners.get(job.owner) ?? "unassigned"
            totals[team] = (totals.get(team) ?? 0) + 1
        }
        return {groups:totals.count(), teams:totals.keys(), totals}
    }"#;
    let input = json!({"jobs":[{"name":"parse","owner":"a"},{"name":"lint","owner":"b"},{"name":"build","owner":"a"}],"owners":{"a":"compiler"}});
    let actual = invoke(&["run", "-", "--args", &input.to_string()], src, true);
    assert_eq!(
        actual,
        json!({"groups":2,"teams":["compiler","unassigned"],"totals":{"compiler":2,"unassigned":1}})
    );
    let schema = invoke(&["schema", "-"], src, true);
    assert_eq!(
        schema["inputSchema"]["properties"]["owners"]["additionalProperties"]["type"],
        "string"
    );
    assert_eq!(
        schema["outputSchema"]["properties"]["totals"]["additionalProperties"]["type"],
        "integer"
    );
}

#[test]
fn map_values_are_independent_after_assignment_and_updates() {
    let src = r#"let original = {"a": 1, "b": 3}
        let copy = original
        copy["a"] = 2
        copy["π"] = 5
        let n = copy.get("a")
        if n == null { throw IOError("missing a") }
        return { original, copy, n, absent: original.get("π") }"#;
    let got = invoke(&["run", "-"], src, true);
    assert_eq!(
        got,
        json!({"original":{"a":1,"b":3},"copy":{"a":2,"b":3,"π":5},"n":2,"absent":null})
    );
    let empty = r#"let m: Map<string, int> = {}
        return m.keys()"#;
    assert_eq!(invoke(&["run", "-"], empty, true), json!([]));
}

#[test]
fn maps_decode_records_and_sort_integer_keys_numerically() {
    let ws = Workspace::new();
    let src = r#"type Info = { team: string }
        let owners = repo.json<Map<int, Info>>("owners.json")
        return {keys:owners.keys(), team:owners.get(10)?.team}"#;
    let args = ["run", "-", "--root", ws.path()];
    ws.write(
        "owners.json",
        r#"{"10":{"team":"ops"},"2":{"team":"test"},"-4":{"team":"core"}}"#,
    );
    assert_eq!(
        invoke(&args, src, true),
        json!({"keys":[-4,2,10],"team":"ops"})
    );
    for bad in [
        r#"{"01":{"team":"core"}}"#,
        r#"{"1":{"team":0}}"#,
        r#"{"1":{"team":"a"},"1":{"team":"b"}}"#,
    ] {
        ws.write("owners.json", bad);
        assert_eq!(invoke(&args, src, false)["phase"], "execute");
    }
}

#[test]
fn bad_maps_are_rejected_before_any_write() {
    let ws = Workspace::new();
    for invalid in [
        "let x = {}",
        "let x = {\"a\":1,\"a\":2}",
        "let x = {\"a\":1,\"b\":true}",
        "let x: Map<bool,int> = {}",
        "let x: Map<string,Missing> = {}",
        "let x: Map<string,int> = {}\nx[1] = 4",
        "let x: Map<string,int> = {}\nx[\"k\"] = false",
        "let x: Map<int,int> = {}\nlet n = x.get(\"2\")",
        "let x: Map<string,int> = {}\nlet n = x.get(\"a\") + 1",
        "let x: Map<string,int> = {}\nlet n = x[\"a\"]",
        "let x = [1,2]\nx[1] = 0",
    ] {
        let src = format!("let marker = out.create(\"ran\", \"x\")\n{invalid}\nreturn 1");
        let failure = invoke(
            &["run", "-", "--write-root", ws.path(), "--allow-create"],
            &src,
            false,
        );
        assert_eq!(failure["phase"], "check", "{invalid}: {failure}");
        assert!(!ws.0.join("ran").exists());
    }
    invoke(
        &["inspect", "-"],
        "function f(m: Map<string,int>): int {\nm[\"x\"] = 1\nreturn 1\n}",
        false,
    );
}
