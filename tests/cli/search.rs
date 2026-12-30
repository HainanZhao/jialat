use super::{invoke, run, Workspace};
use serde_json::json;

#[test]
fn prepush_checks_relative_links_and_reports_root_escapes() {
    let ws = Workspace::new();
    ws.write(
        "README.md",
        "[escape](../outside.md)\n[doc](./docs/page.md)",
    );
    ws.write(
        "docs/page.md",
        "[home](../README.md)\n[root](../)\n[missing](./missing.md)",
    );
    let report = run(&[
        "tools/prepush.jlt",
        "--root",
        ws.path(),
        "--require-permissions",
    ]);
    assert_eq!(
        report,
        json!({"ok":false,"paths":[],"broken":[
            {"file":"README.md","link":"../outside.md"},
            {"file":"docs/page.md","link":"./missing.md"}
        ]})
    );
}

#[test]
fn workspace_scans_honor_repository_local_exclusions() {
    let ws = Workspace::new();
    ws.write(".git/info/exclude", "/drafts/\n/*.md\n");
    ws.write(".gitignore", "!/keep.md\n");
    ws.write("drafts/review.md", "-----BEGIN PRIVATE KEY-----\n");
    ws.write("omit.md", "needle");
    ws.write("keep.md", "needle");
    ws.write("src/visible.md", "needle");
    let source = r#"return {
        paths: [f.path for f in repo.files("**/*.md")],
        count: repo.search("needle", inFiles: "**/*.md").count()
    }"#;
    let expected = json!({"paths":["keep.md","src/visible.md"],"count":2});
    let args = [
        "run",
        "-",
        "--root",
        ws.path(),
        "--allow",
        "repo.files,repo.search",
    ];
    assert_eq!(invoke(&args, source, true), expected);
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    assert_eq!(
        invoke(&[&args[..], &["--isolated"]].concat(), source, true),
        expected
    );
    invoke(
        &[
            "eval",
            r#"repo.read(".git/info/exclude")"#,
            "--root",
            ws.path(),
        ],
        "",
        false,
    );
}

#[cfg(unix)]
#[test]
fn workspace_scans_do_not_follow_external_git_exclusions() {
    let ws = Workspace::new();
    let other = Workspace::new();
    other.write("info/exclude", "source.txt\n");
    std::os::unix::fs::symlink(&other.0, ws.0.join(".git")).unwrap();
    ws.write("source.txt", "needle");
    let args = [
        "eval",
        r#"repo.search("needle").count()"#,
        "--root",
        ws.path(),
    ];
    assert_eq!(run(&args), 1);
}

#[test]
fn summary_counts_visible_occurrences_and_reports_exclusions_without_content() {
    let ws = Workspace::new();
    ws.write("good.txt", "match match\n".repeat(60));
    ws.write("blocked.txt", "match\n-----BEGIN PRIVATE KEY-----");
    ws.write(".env", "match");
    ws.write("binary.txt", b"match\0");
    ws.write("invalid.txt", b"match\xff");
    ws.write("mail.rs", "// match person@example.invalid match\n");
    let invoke = |source, ok, isolated| {
        let base = ["run", "-", "--root", ws.path(), "--allow", "repo.search"];
        let options = if isolated {
            [&base[..], &["--isolated"]].concat()
        } else {
            base.to_vec()
        };
        invoke(&options, source, ok)
    };
    let source = "return repo.search(\"match\").summary";
    let expected = json!({"visibleMatches":122,"complete":false,"sensitiveSkipped":2,
        "binarySkipped":1,"invalidUtf8Skipped":1,"redactions":1});
    assert_eq!(invoke(source, true, false), expected);
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    assert_eq!(invoke(source, true, true), expected);
    assert!(
        invoke("return repo.search(\"match\").count()", false, false)["error"]
            .as_str()
            .unwrap()
            .contains("incomplete search")
    );
    assert!(
        invoke("return repo.search(\"match\").summary.hits", false, false)["error"]
            .as_str()
            .unwrap()
            .contains("unknown field")
    );
    assert_eq!(
        invoke(
            "return repo.search(\"match\", inFiles:\"good.txt\").summary",
            true,
            false
        ),
        json!({"visibleMatches":120,"complete":true,"sensitiveSkipped":0,
            "binarySkipped":0,"invalidUtf8Skipped":0,"redactions":0})
    );
}

#[test]
fn search_previews_keep_exclusions_inside_records() {
    let ws = Workspace::new();
    ws.write("a.txt", "match\n".repeat(28));
    ws.write("b.bin", b"\0match");
    let go = |src: &str, ok| invoke(&["run", "-", "--root", ws.path()], src, ok);
    let preview = go(r#"return repo.search("match")"#, true);
    let result = go(
        r#"let scan = repo.search("match")
        return { files: repo.files().count(), nested: {scan} }"#,
        true,
    );
    assert_eq!(result["files"], 2);
    assert_eq!(result["nested"]["scan"], preview);
    assert_eq!(preview["hits"].as_array().unwrap().len(), 20);
    assert_eq!(preview["binarySkipped"], 1);
    let err = go(
        r#"let r = { scan:repo.search("match") }
        return r.scan.count()"#,
        false,
    );
    assert!(err["error"].as_str().unwrap().contains("incomplete search"));
    ws.write("a.txt", format!("match{}\n", "x".repeat(200)).repeat(28));
    let result = go(
        r#"return { a: repo.search("match"), b: repo.search("match") }"#,
        true,
    );
    for key in ["a", "b"] {
        assert_eq!(result[key]["total"], 28);
        assert_eq!(result[key]["binarySkipped"], 1);
        assert_eq!(result[key]["truncated"], true);
        assert!(!result[key]["hits"].as_array().unwrap().is_empty());
    }
}

#[test]
fn invalid_utf8_keeps_the_preview_but_prevents_complete_answers() {
    let ws = Workspace::new();
    ws.write("bad.py", b"match\xff");
    ws.write("good.py", "match");
    let go = |src: &str, ok| invoke(&["run", "-", "--root", ws.path()], src, ok);
    let result = go(r#"return repo.search("match")"#, true);
    assert_eq!(result["total"], 1);
    assert_eq!(result["invalidUtf8Skipped"], 1);
    assert_eq!(result["hits"][0]["path"], "good.py");
    for src in [
        r#"return repo.search("match").count()"#,
        r#"return repo.search("match").take(1)"#,
        r#"return repo.search("match").skip(99)"#,
    ] {
        let err = go(src, false);
        assert!(err["error"].as_str().unwrap().contains("bad.py"));
        assert!(err["error"]
            .as_str()
            .unwrap()
            .contains("invalidUtf8Skipped=1"));
    }
    go(r#"return repo.read("bad.py").text"#, false);
}

#[test]
fn protected_files_only_invalidate_matching_searches() {
    let ws = Workspace::new();
    ws.write("a.py", "user = 1\n");
    ws.write(".env", "user");
    ws.write("src/secret.py", "user");
    let go = |s: &str, ok| invoke(&["run", "-", "--root", ws.path()], s, ok);
    assert_eq!(
        go(
            r#"let rows: string[] = []
        for h in repo.search("user", inFiles:"*.py") { rows.push(h.path) }
        return rows"#,
            true
        ),
        json!(["a.py"])
    );
    assert_eq!(
        go(
            r#"return repo.search("user",inFiles:"*.py").hiddenPaths"#,
            true
        ),
        0
    );
    let preview = go(r#"return repo.search("user", inFiles:"**/*.py")"#, true);
    assert_eq!(preview["total"], 1);
    assert_eq!(preview["sensitiveSkipped"], 1);
    assert!(!preview.to_string().contains("secret"));
    let error = go(
        r#"return repo.search("user", inFiles:"**/*.py").count()"#,
        false,
    );
    assert!(!error.to_string().contains("secret"));
    assert_eq!(go(r#"return repo.search("user").hiddenPaths"#, true), 2);
}

#[test]
fn protected_directories_contribute_once_only_for_matching_descendants() {
    let ws = Workspace::new();
    ws.write("a.py", "user");
    ws.write(".ssh/id_rsa", "user");
    ws.write("src/.aws/nested/notes.txt", "user");
    ws.write("src/.aws/.ignore", b"\xff");
    let go = |s: &str, ok| invoke(&["run", "-", "--root", ws.path()], s, ok);
    let count = r#"return repo.search("user",inFiles:"**/*.py").count()"#;
    assert_eq!(go(count, true), 1);
    ws.write("src/.aws/nested/private.py", b"\xff");
    ws.write("src/.aws/other.py", "user");
    assert_eq!(
        go(r#"return repo.search("user",inFiles:"*.py").count()"#, true),
        1
    );
    let result = go(
        r#"let s = repo.search("user",inFiles:"**/*.py")
        return {scan:s, hidden:s.hiddenPaths, skipped:s.skipped}"#,
        true,
    );
    assert_eq!(result["hidden"], 1);
    assert_eq!(result["skipped"], json!([]));
    assert_eq!(result["scan"]["total"], 1);
    assert_eq!(result["scan"]["sensitiveSkipped"], 1);
    assert!(result["scan"].get("invalidUtf8Skipped").is_none());
    for answer in [result, go(count, false)] {
        for name in [".aws", ".ssh", "private.py", "other.py"] {
            assert!(!answer.to_string().contains(name));
        }
    }
}

#[test]
fn typed_search_skips_never_name_protected_paths() {
    let ws = Workspace::new();
    ws.write(".env", "hidden");
    ws.write("a.log", "log\npassword=Planted_Canary_73\n");
    ws.write("b.bin", b"foo\0");
    ws.write("c.txt", b"foo\xff");
    ws.write("d.txt", "-----BEGIN PRIVATE KEY-----");
    let src = r#"let s = repo.search("foo")
        return { hidden:s.hiddenPaths, skipped:s.skipped.map(f => {path:f.path, category:f.category, line:f.line}) }"#;
    let result = invoke(&["run", "-", "--root", ws.path()], src, true);
    assert_eq!(
        result,
        json!({"hidden":1,"skipped":[
            {"path":"a.log","category":"literalCredential","line":2},
            {"path":"b.bin","category":"binary","line":null},
            {"path":"c.txt","category":"invalidUtf8","line":null},
            {"path":"d.txt","category":"privateKey","line":1}
        ]})
    );
    let err = invoke(
        &["eval", r#"repo.search("foo").count()"#, "--root", ws.path()],
        "",
        false,
    );
    assert!(!err.to_string().contains(".env"));
    assert!(!err.to_string().contains("Planted"));
}

#[test]
fn a_script_visits_every_match_with_its_whole_line() {
    let ws = Workspace::new();
    let long = format!("{}TODO end", "x".repeat(400));
    ws.write("b.txt", "TODO b\n".repeat(30));
    ws.write("a.txt", format!("none\n{long}\n"));
    let go = |src: &str, ok| invoke(&["run", "-", "--root", ws.path()], src, ok);
    let src = r#"let rows: string[] = []
        for hit in repo.search("TODO") { rows.push("{hit.path}:{hit.line}:{hit.column}") }
        return { n: rows.count(), first: rows.get(0), last: rows.get(30) }"#;
    assert_eq!(
        go(src, true),
        json!({"n":31,"first":"a.txt:2:401","last":"b.txt:30:1"})
    );
    for (src, expected) in [
        (
            r#"return repo.search("TODO").map(h => h.text).get(0)"#,
            json!(long),
        ),
        (
            r#"return repo.search("TODO").filter(h => h.path == "a.txt").count()"#,
            json!(1),
        ),
        (
            r#"let hits = repo.search("TODO")
            let n = 0
            for h in hits { n = n + 1 }
            return n == hits.count()"#,
            json!(true),
        ),
        (
            r#"return repo.search("TODO").take(1).map(h => h.line)"#,
            json!([2]),
        ),
        (
            r#"return repo.search("absent").map(h => h.line)"#,
            json!([]),
        ),
        (
            r#"function name(h: Hit): string { return h.path }
            return name(repo.search("TODO", regex: true)[0])"#,
            json!("a.txt"),
        ),
    ] {
        assert_eq!(go(src, true), expected, "{src}");
    }
    // Returning the search itself still gives a bounded preview.
    let preview = run(&["eval", r#"repo.search("TODO")"#, "--root", ws.path()]);
    assert_eq!(preview["total"], 31);
    assert_eq!(preview["hits"].as_array().unwrap().len(), 20);
    let err = go(r#"return repo.search("TODO").map(h => h.snippet)"#, false);
    assert!(
        err["error"].as_str().unwrap().contains("Hit.snippet"),
        "{err}"
    );

    // A skipped file must not look like a complete list, even with no matches.
    std::fs::write(ws.0.join("c.bin"), b"\0TODO").unwrap();
    for src in [
        r#"for h in repo.search("absent") { return h.line }
           return 0"#,
        r#"return repo.search("TODO").map(h => h.line).count()"#,
    ] {
        let err = go(src, false);
        assert!(
            err["error"].as_str().unwrap().contains("binarySkipped=1"),
            "{err}"
        );
    }
    assert_eq!(
        go(
            r#"return repo.search("TODO", inFiles: "*.txt").map(h => h.line).count()"#,
            true
        ),
        31
    );
}

#[test]
fn visiting_rejects_hidden_text_and_excess_bytes_even_for_one_requested_hit() {
    let ws = Workspace::new();
    let src = r#"return repo.search("after").take(1).map(h => h.text)"#;
    let go = || invoke(&["run", "-", "--root", ws.path()], src, false);
    ws.write(
        "data.ts",
        "const email = \"Short7@example.invalid\"; after\n",
    );
    let err = go();
    assert!(err["error"].as_str().unwrap().contains("redactions=1"));
    assert!(!err.to_string().contains("Short7"));

    // The whole line belongs to every hit. The byte budget can run out
    // long before the match count does.
    ws.write(
        "data.ts",
        format!("{}{}", "after ".repeat(17), "x".repeat(1 << 20)),
    );
    let err = go();
    assert!(err["error"].as_str().unwrap().contains("16 MiB"), "{err}");
    assert_eq!(
        run(&[
            "eval",
            r#"repo.search("after").count()"#,
            "--root",
            ws.path()
        ]),
        17
    );
}

#[test]
fn too_many_matches_fail_instead_of_stopping_early() {
    let ws = Workspace::new();
    ws.write("a.txt", format!("{}\n", "a".repeat(100)).repeat(1001));
    let src = |tail: &str| format!(r#"return repo.search("a").{tail}"#);
    let go = |s: &str, ok| invoke(&["run", "-", "--root", ws.path()], s, ok);
    let err = go(&src("map(h => h.line).count()"), false);
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("100100 matches, too many"),
        "{err}"
    );
    assert_eq!(go(&src("count()"), true), 100_100);
}
