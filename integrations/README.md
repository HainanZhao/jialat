# Connect an agent

Give the agent the [short CLI guide](agent.md) or expose a few read methods through the built-in stdio MCP server. Keep the trusted runner and its configuration outside the workspace. Start with a folder that contains only data the agent may see.

## Register a read-only host

Run one of these commands with trusted absolute paths. The Codex registration is user-wide. Any session with access to that server can query the configured folder. Claude Code's local scope is specific to the current project.

```sh
codex mcp add jialat -- /path/to/jialat mcp --root /path/to/workspace --allow repo.files,repo.read,repo.search
claude mcp add --scope local --transport stdio jialat -- /path/to/jialat mcp --root /path/to/workspace --allow repo.files,repo.read,repo.search
```

Check with `codex mcp get jialat` or `claude mcp list`. Remove with `codex mcp remove jialat` or `claude mcp remove --scope local jialat`. The same command after `--` works with compatible stdio MCP clients. Use absolute paths to `jialat.exe` and the workspace on Windows. The server accepts the legacy initialization handshake and the [2026-07-28 discovery protocol](https://modelcontextprotocol.io/specification/2026-07-28/server/discover) with per-request version and capability metadata.

The host can append `--strict-privacy` and `--require-permissions` to require source screening and exact headers. Lower the defaults with `--max-calls` (10,000), `--max-steps` (1,000,000), `--deadline-ms` (30,000), `--max-memory-mib` (256) or `--max-output-bytes` (4,096). The server refuses higher ceilings, write grants and process grants at startup. Budgets apply to each child. The host keeps the registered directory open. If its path is replaced, new plans and executions fail until the host reconnects.

## Request flow

1. Call `jialat_discover` with `{}` for names. Send `{"query":"repo.read"}` for its typed signature. In-memory text and JSON functions are always available.
2. Call `jialat_plan` with `{"source":"permissions { repo.read }\nreturn repo.read(\"build.log\").text.matchLines(\"^ERROR \").count()"}`. Check the effects, targets, limits and plan ID.
3. Call `jialat_run` with only `{"planId":"<reviewed ID>"}`. The server consumes that pending plan and passes the original source to a fresh [isolated runner](../runtime.md#isolate-a-read-only-task). The agent sends the source once.

Named tasks accept an `args` object in `jialat_plan`. For example, the following request arguments bind the filename as typed input. The server sends source and inputs to the runner through a private pipe. Changing the arguments requires a new plan.

```json
{"source":"permissions { repo.read }\ntask size(path:string) needs repo:ReadDir { return try repo.read(path).text.length() }","args":{"path":"build.log"}}
```

The server retains up to eight distinct pending plans in memory per connection. Replanning the same invocation refreshes the existing entry. Disconnecting discards the cache. Requests are sequential, limited to 64 KiB per line and 128 runner launches per connection. A plan and a run each cost one launch. Check `isError` before using a result. Execution requires a supported isolation backend. On Windows, the experimental runner starts its own AppContainer worker. The host keeps the workspace open without delete sharing until disconnect.

The host's allow list is the authority. A client that can request a plan can also submit its ID. Require client-side human confirmation where the deployment calls for it. Use the [host-controlled CLI workflow](../runtime.md#approve-and-recover-a-task) for scripts that need write handles or external programs. Calling a remote provider from JIALAT uses the [module feature](../runtime.md#call-an-mcp-tool).

## Publish a result

A host can authorize one JSON report by choosing the output filename and request ID at startup. Use separate trusted directories for the workspace, reports and the private journal. Start with an existing reports directory and create a journal with `jialat journal init /path/to/journal`.

```sh
jialat mcp --root /path/to/workspace --allow repo.read --publish report.json --write-root /path/to/reports --journal /path/to/journal --request-id build-42
```

The plan lists the host's publication target. Call `jialat_publish` with the reviewed `planId` to evaluate the script in the isolated worker and publish its complete screened JSON result. An existing destination causes a conflict. The host reserves the request before publishing and records the outcome before responding. After a disconnect, reconnect with the same options and call `jialat_receipt` with `{}`. The CLI also accepts `jialat receipt --request-id build-42 --journal /path/to/journal`. Assign a fresh host request ID for each independent publication.

## Check client compatibility

On a Mac with both clients and `sandbox-exec`, run `python3 -B tools/check_mcp_hosts.py target/release/jialat` from the checkout. The check gives both clients disposable settings and denies them network access. Codex uses its local app-server tool API to discover methods, plan and run a typed read, and check replay and permission refusals. Add `--publish` to exercise fixed-result publication and receipt lookup. Claude Code connects directly and reports its connection status. No model turn runs.

macOS can refuse a second sandbox inside an already sandboxed client. Discovery and planning may succeed while execution fails with `macOS isolation unavailable`. The runner refuses to execute in that case. The Codex check uses private pipes to an independently started MCP host so the client and runner can each enforce their own sandbox. A separate macOS test verifies the nested failure. Linux and macOS tests exercise the stdio server directly.
