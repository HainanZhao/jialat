use super::{invoke, json, run, Workspace};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::Duration;

#[test]
fn parallel_map_validates_the_callback_and_preserves_order() {
    let ws = Workspace::new();
    ws.write("a.json", "[1,2]");
    ws.write("b.json", "[4]");
    let source = r#"type Input = { path: string }
        task load(files: Input[]) {
          return files.parallelMap(2, f => repo.json<int[]>(f.path)).map(xs => xs.sum())
        }"#;
    let flags = [
        "run",
        "-",
        "--root",
        ws.path(),
        "--allow",
        "repo.read",
        "--args",
    ];
    let args = r#"{"files":[{"path":"b.json"},{"path":"a.json"}]}"#;
    let call = |args: &str, ok| invoke(&[&flags[..], &[args]].concat(), source, ok);
    assert_eq!(call(args, true), json!([4, 3]));
    assert_eq!(call(r#"{"files":[]}"#, true), json!([]));
    let oversized = json!({"files":vec![json!({"path":"missing.json"});65]}).to_string();
    assert!(call(&oversized, false)["error"]
        .as_str()
        .unwrap()
        .contains("64 items"));
    for workers in ["0", "9", "false"] {
        invoke(
            &[&flags[..], &[args]].concat(),
            &source.replace("parallelMap(2", &format!("parallelMap({workers}")),
            false,
        );
    }
    for flag in ["--max-steps", "--max-calls"] {
        let err = invoke(&[&flags[..], &[args, flag, "1"]].concat(), source, false);
        assert!(err["error"].as_str().unwrap().contains("budget"), "{err}");
    }
    for bad in [
        "f => repo.read(f.absent)",
        "f => out.create(f.path, \"x\")",
        "f => repo.read(repo.read(f.path).text)",
    ] {
        invoke(
            &["inspect", "-"],
            &source.replace("f => repo.json<int[]>(f.path)", bad),
            false,
        );
    }
}

#[test]
fn parallel_reads_check_grants_share_limits_and_report_cancellation() {
    assert_eq!(
        invoke(
            &["run", "-"],
            "let parallel = true\nif parallel { return 1 }\nreturn 0",
            true
        ),
        1
    );
    let ws = Workspace::new();
    ws.write("data.json", "[3,4]");
    ws.write("note.txt", "ready");
    let flags = ["run", "-", "--root", ws.path(), "--allow", "repo.read"];
    let src = r#"let pair = parallel { numbers: repo.json<int[]>("data.json"), note: repo.read("note.txt") }
return { total: pair.numbers.sum(), note: pair.note.text }"#;
    assert_eq!(invoke(&flags, src, true), json!({"total":7,"note":"ready"}));
    let error = invoke(&[&flags[..], &["--max-calls", "1"]].concat(), src, false);
    assert!(error["error"].as_str().unwrap().contains("budget"));
    invoke(&["inspect", "-", "--allow", "none"], src, false);
    invoke(
        &["inspect", "-"],
        r#"return parallel { a: out.writeJson("x.json",1) }"#,
        false,
    );
    let failure = r#"return parallel { a:repo.read("note.txt"), b:repo.read("missing.txt"), c:repo.read("data.json") }"#;
    let error = invoke(
        &[&flags[..], &["--max-workers", "1"]].concat(),
        failure,
        false,
    );
    assert_eq!(
        error["parallel"],
        json!(["completed", "failed", "cancelled"])
    );
}

#[test]
fn piped_values_are_screened_typed_and_bound_to_approval() {
    let ws = Workspace::new();
    ws.write(
        "read.jlt",
        "permissions { stdin.text }\nreturn stdin.json<int[]>().sum()",
    );
    let file = ws.0.join("read.jlt");
    let file = file.to_str().unwrap();
    let args = [file, "--allow", "stdin.text", "--require-permissions"];
    assert_eq!(invoke(&args, "[1,2,3]", true), 6);
    invoke(&args, "[1,true]", false);
    invoke(&[file, "--allow", "none"], "[]", false);
    invoke(&[file, "--args", "-"], "[]", false);
    invoke(
        &["eval", "stdin.text().length()"],
        "-----BEGIN PRIVATE KEY-----",
        false,
    );
    let plan = invoke(&["plan", file, "--allow", "stdin.text"], "[1]", true);
    let approved = [
        file,
        "--allow",
        "stdin.text",
        "--approve-plan",
        plan["planId"].as_str().unwrap(),
    ];
    invoke(&approved, "[2]", false);
    assert_eq!(invoke(&approved, "[1]", true), 1);
    assert_eq!(
        invoke(&["eval", "stdin.csv()"], "a,b\n1,\"x,y\"\n", true),
        json!([["a", "b"], ["1", "x,y"]])
    );
    assert_eq!(
        invoke(&["eval", "stdin.jsonl().count()"], "1\n2\n", true),
        2
    );
    assert_eq!(
        invoke(&["eval", "stdin.jsonl<int>().sum()"], "1\n2\n", true),
        3
    );
    invoke(&["eval", "stdin.jsonl<int>().count()"], "1\ntrue\n", false);
    invoke(&["eval", "stdin.jsonl().count()"], "1\n{bad}\n", false);
}

#[test]
fn imports_share_helpers_and_bind_approved_source() {
    let ws = Workspace::new();
    ws.write("base.jlt", "function double(x: int) { return x * 2 }");
    ws.write(
        "math.jlt",
        "import \"base.jlt\"\nfunction four(x:int) { return double(double(x)) }",
    );
    let src = "permissions {}\nimport \"math.jlt\"\nimport \"base.jlt\"\nreturn four(3)";
    let flags = ["--imports", ws.path(), "--allow", "none"];
    let plan = invoke(&[&["plan", "-"][..], &flags].concat(), src, true);
    let args = [
        &[
            "run",
            "-",
            "--approve-plan",
            plan["planId"].as_str().unwrap(),
        ][..],
        &flags,
    ]
    .concat();
    assert_eq!(invoke(&args, src, true), 12);
    for bad in [
        "function double(x:int) { return 4 }",
        "import \"math.jlt\"",
        "return 1",
    ] {
        ws.write("base.jlt", bad);
        invoke(&args, src, false);
    }
    invoke(
        &["inspect", "-", "--imports", ws.path()],
        "import \"../outside.jlt\"\nreturn 1",
        false,
    );
}

#[test]
fn web_batch_validates_routes_before_dispatch_and_orders_replies() {
    let ws = Workspace::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    ws.write(
        "routes.json",
        json!({"a":format!("{base}/a"),"b":format!("{base}/b")}).to_string(),
    );
    let path = ws.0.join("routes.json");
    let flags = [
        "--web",
        path.to_str().unwrap(),
        "--allow",
        "web.fetchAll,web.read",
        "--timeout-ms",
        "5000",
    ];
    let eval = |expr, ok| invoke(&[&["eval", expr][..], &flags].concat(), "", ok);
    eval(r#"web.fetchAll(["a","unknown"])"#, false);
    invoke(
        &[
            &["eval", r#"web.fetchAll(["a","b"])"#, "--max-calls", "1"][..],
            &flags,
        ]
        .concat(),
        "",
        false,
    );
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
    listener.set_nonblocking(false).unwrap();
    let peer = std::thread::spawn(move || {
        for size in [2, 2, 1, 1] {
            let mut pending = Vec::new();
            for _ in 0..size {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let a = line.starts_with("GET /a ");
                assert!(a || line.starts_with("GET /b "));
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                pending.push((reader.into_inner(), a));
            }
            for (mut stream, a) in pending {
                let body = if a { "1" } else { "2" };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        }
    });
    assert_eq!(
        eval(r#"web.fetchAll<int>(["b","a"],2)"#, true),
        json!([2, 1])
    );
    assert_eq!(
        eval(
            r#"parallel { first:web.json<int>("b"), second:web.read("a") }"#,
            true
        ),
        json!({"first":2,"second":"1"})
    );
    assert_eq!(eval(r#"web.json<int>("a")"#, true), 1);
    eval(r#"web.json<bool>("a")"#, false);
    peer.join().unwrap();
    assert!(run(&["tools", "web.json"])["web"]["json"].is_string());
}
