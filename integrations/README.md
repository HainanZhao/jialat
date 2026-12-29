# Connect an agent

Give the agent the [short CLI guide](agent.md) or expose a few read methods through the built-in stdio MCP server. Keep the trusted runner and its configuration outside the workspace. Start with a folder that contains only data the agent may see.

## Register a read-only host

Run one of these commands with trusted absolute paths. The Codex registration is user-wide. Any session with access to that server can query the configured folder. Claude Code's local scope is specific to the current project.

```sh
codex mcp add jialat -- /path/to/jialat mcp --root /path/to/workspace --allow repo.files,repo.read,repo.search
claude mcp add --scope local --transport stdio jialat -- /path/to/jialat mcp --root /path/to/workspace --allow repo.files,repo.read,repo.search
```

Check with `codex mcp get jialat` or `claude mcp list`. Remove with `codex mcp remove jialat` or `claude mcp remove --scope local jialat`. The same command after `--` works with any compatible stdio MCP client.

## Request flow

1. Call `jialat_discover` with `{}` for names. Send `{"query":"repo.read"}` for its typed signature. In-memory text and JSON functions are always available.
2. Call `jialat_plan` with `{"source":"return repo.read(\"build.log\").text.matchLines(\"^ERROR \").count()"}`. Check the effects, limits and plan ID.
3. Call `jialat_run` with only `{"planId":"<reviewed ID>"}`. The server consumes that pending plan and passes the original source to a fresh [isolated runner](../runtime.md#isolate-a-read-only-task). The agent sends the source once.

The server retains up to eight distinct pending plans in memory per connection. Replanning identical source refreshes the existing entry. Disconnecting discards the cache. Requests are sequential, limited to 64 KiB per line and 128 child launches per connection. A plan and a run each cost one launch. Check `isError` before using a result. Execution requires a supported macOS or Linux isolation backend.

The host's allow list is the authority. A client that can request a plan can also submit its ID. Require client-side human confirmation for `jialat_run` if needed. This server offers no shell, writes, extra grants, or journal access. For changes use the [host-controlled CLI workflow](../runtime.md#approve-and-recover-a-task). Calling a remote provider from JIALAT is a separate [module feature](../runtime.md#call-an-mcp-tool).
