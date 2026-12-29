# Extending JIALAT with tool modules

A module is a named contract. A provider implements it. A binding connects the two with a limited set of grants. This lets the same task run against local code, a test fixture or an MCP server. The compiler only needs the contract. Calls use the same syntax as the [standard toolkit](toolkit.md).

```jialat
task openTitles(query: string) needs issues: Issues {
  return [issue.title for issue in try issues.search(query) if issue.open]
}
```

Single-input module calls take one positional argument. Methods with multiple inputs require named arguments because JSON object order carries no meaning. The adapter converts both forms into named fields. The session call is `issues.search("parser")` when the host has granted that method. A project can expose additional modules such as `docs` or `tickets` without adding keywords. There is no global call-by-name escape from the grant checks.

## Use the native CLI

The [native workflow](runtime.md#call-an-mcp-tool) loads one contract with
`--module`. The host separately approves a local stdio executable, a hash
of the contract and the permitted method mappings with `--mcp`. The
[Issues example](examples/issues.jlt) and [standalone server](tools/issues_server.py)
are included in the package. The Rust CLI and server use separate schema
definitions. The [integration tests](tests/cli/mcp.rs) also exercise a
different contract against an independent subprocess.

## Run the Python prototype

Use Python 3.9 or later from the project root. No packages, credentials or server required.

```sh
python3 tools/api.py --module modules/issues.json Issues.search
python3 tools/demo.py
python3 -m unittest discover -s tools -v
```

The first command reads only the [local contract](modules/issues.json) and catalog. It returns the method and relevant types. Supply multiple `--module` arguments to combine contracts. Add `--json` for structured discovery.

```text
Issues.search(query: string): Issue[] throws ModuleError
type Issue = { id: int, title: string, open: bool }
```

The [demo](tools/demo.py) implements the equivalent of the [example task](examples/issues.jlt) in Python. It exercises a local provider and a two-page MCP fixture in memory, checks that the returned records agree and prints the compact view. No JIALAT execution, real server launch or HTTP connection occurs.

## Adding a module

1. Define a contract with a unique upper-camel-case name, version, named records and methods. Each method declares input and return types. Only trusted host configuration supplies provider targets. A manifest containing a target is invalid. Load files through `Module.load(path)` to reject duplicate keys. The prototype supports required named fields, string, bool, signed 64-bit int, arrays and nonrecursive records. It rejects unsupported types. No executable code, command lines, endpoints or secrets belong in a contract.
2. Register a trusted host provider. Its `bind(tools)` checks the allowed descriptors against the available service. Its `invoke(target, arguments)` returns a structured value or raises `ModuleError`. The [binding](tools/modules.py) checks the grant, validates inputs before dispatch and validates results before they reach the program. A provider runs in the host trust boundary. Project manifests must never load arbitrary host code.
3. Select grants independently. For example, a search-only session can use the following Python host code from the tools directory.

```python
from demo import CONTRACT, LocalIssues
from modules import Binding, Module

contract = Module.load(CONTRACT)
issues = Binding(contract, {"search": "search_issues"}, LocalIssues())
rows = issues.call("search", query="tabs")
```

4. To use a compatible MCP service, supply `MCP(exchange)` as the provider. The trusted host's synchronous exchange function accepts one JSON-RPC request dictionary and returns its response dictionary. It owns transport, authentication, timeouts, message-size limits and server identity. The demo uses `Fixture()` as that function. The Rust CLI supplies its own local stdio transport.
5. Keep the schema and grant policy separate. The example contract contains `get`, but a binding granted only `search` rejects `get` before dispatch. An offline catalog lists declarations. Use `lookup("Issues", [issues])` from `tools/api.py` with a bound provider for a grant-filtered module catalog. The offline CLI intentionally shows the whole contract. Discovering another remote tool never grants access to it.

## MCP mapping

The prototype targets the [2026-07-28 MCP tools protocol](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) with [per-request metadata](https://modelcontextprotocol.io/specification/2026-07-28/basic). Adapters for [earlier protocol revisions](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) would handle their own initialization and negotiation.

| Stage | Mapping |
| --- | --- |
| Bind | Page through `tools/list`. Check target names and input and output schemas for granted methods. Reject duplicate tools, cursor cycles and schema drift. |
| Invoke | Send `tools/call` with the host-selected target and validated named arguments. Correlate the response ID. No automatic retries. |
| Decode | Validate `structuredContent` against the closed contract. Ignore duplicate textual representations. Reject text-only results for typed methods. |
| Present | Keep the typed result for local computation. Apply the host's [output views](results.md) only to what the model needs to see. |
| Fail | Distinguish denied access, invalid shape, transport failure, RPC error, tool failure and required additional input. Never convert a failed search into an empty successful result. |

The prototype ignores schema documentation strings, property order and the order of required names. Matching retains validation constraints and literal property names such as `title`. References and unsupported constraints are refused. Optional fields, streaming, text or media adapters, dynamic refresh and interactive input are outside this demo. The fixture declares service schemas independently of the client. It remains an in-memory test double. The native client has been tested with local stdio processes. Compatibility with external hosted providers is unverified.

## Runtime design decisions

- The host should pin provider identity, contract revision and allowed operations separately from project data. Reject name collisions and require explicit rebinding after a contract change. The prototype records the version but has no package resolver or lockfile.
- The host should enforce resource limits, approval for sensitive actions and restrictions on arguments and data crossing trust boundaries. A server's hints, tool descriptions and returned content are untrusted. A local read grant does not authorize uploading files.
- A lost response may follow a completed side effect. Report uncertain completion to the caller. Avoid implicit replay. A remote write has no automatic filesystem undo.
- Local filtering saves **model context**. It does not reduce the bytes already returned by a remote server. Prefer a projection, filter or page size on the service when its contract supplies one. Preserve full values until presentation and avoid placing duplicate JSON text and tabular output in context.
- Deployment as an MCP server is a separate direction. A host could publish selected JIALAT tasks with input and result schemas while retaining control of `needs` bindings. Publishing is opt-in and is not implemented here.
