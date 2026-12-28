# Results an agent can afford to read

**Keep types inside the program. Choose a representation only when something crosses a boundary.** A task that searches 10,000 files and returns a count should send one integer to the model. It should never serialize 10,000 intermediate records for the model to read.

## Default views

| Result | Model sees | Reason |
| --- | --- | --- |
| Integer, boolean or null | Literal | No wrapper needed |
| File range, diff or log | Text with source and range metadata outside the body | Keep indentation and avoid quoting every line |
| One record, error, nested value or mixed variants | Compact JSON | Keep names close to values |
| Two or more records with the same flat scalar fields | Header once, then escaped tab-separated rows | Avoid repeating keys |
| Empty array | `[]` | Distinguish no matches from incomplete work |
| Binary | Size and scoped retrieval reference | Avoid base64 in context |

This is a presentation policy for a host that knows the return type. A conventional API client can request normal JSON. A host that requires JSON but needs compact tables can use a JSON array with the column names in the first row. Never make an agent parse its own previous display text to continue a program. Keep the underlying typed result in the session.

For example, a projection of three search results could look like this in the model's context.

```text
path	line	column	snippet
src/main.ts	15	3	parse(input)
src/io.ts	21	5	return parse(text)
src/a b.ts	90	2	parse(buffer)
```

The equivalent shared-header JSON is also valid JSON.

```json
[["path","line","column","snippet"],["src/main.ts",15,3,"parse(input)"],["src/io.ts",21,5,"return parse(text)"],["src/a b.ts",90,2,"parse(buffer)"]]
```

For a single failure, keep the labels.

```json
{"status":"failed","passed":200,"failed":1,"log":"run/1"}
```

### Table rules

Use declaration order and ASCII identifier headers. A tab separates fields and LF separates rows. Escape backslash first as `\\`, then tab, LF and CR as `\t`, `\n` and `\r`. Reserve the entire unescaped field `\N` for null. An empty field means an empty string. Numbers and booleans use JSON spelling. Decode once using the declared column types. Without a schema the string "1" and integer 1 look identical, so use JSON for interchange with untyped consumers. Fall back to JSON for nested values or unsupported control characters. File content, paths and subprocess output remain untrusted data regardless of format.

### Output budgets

1. Execute filters, aggregations and field selection before rendering. A failed or incomplete scan must never produce an authoritative count.
2. Default to a preview of up to 20 rows and 1,024 tokens including metadata, whichever comes first. These are trial defaults. An embedding host sets its tokenizer and may lower the budget. Reserve room for continuation information before selecting rows.
3. When results remain, include an opaque, session-bound cursor and shown count in separate host metadata. Repeat headers on continuation. Return a bounded reference for a single oversized item. Never split a table row or return invalid JSON. If even metadata cannot fit, return a budget error.
4. Cursors refer to retained results. Expired cursors fail explicitly. They do not re-run commands or silently read a newer file. Read permissions still apply. Distinguish display truncation from a failed operation or incomplete capture of a subprocess log.
5. Aggregate failures first. Retain logs under a bounded host policy. If unavailable, say so. A compact result must preserve exit status and failure evidence.

### What the Python prototype enforces

`preview(rows, reference)` in [views.py](tools/views.py) selects at most 20 complete rows and includes a retrieval reference and shown count when rows are omitted. It handles empty results, reorders columns by the first row and uses JSON when a table would be ambiguous. The host supplies and retains the reference. The prototype has no backing cursor store. A single-element list stays a list in this preview.

Both `preview` and `tests_view` accept a cost function and a budget. For actual token measurement pass `cost=lambda text: len(enc.encode_ordinary(text))`. The dependency-free default counts UTF-8 bytes with a 1,024-byte limit. A large unknown log returns status, capture completeness and a log reference. A small one preserves the text too. These limits govern what reaches the model. The prototype still takes materialized inputs.

## Command-aware views inspired by RTK

[RTK's command filters and savings reports](https://github.com/rtk-ai/rtk#out-of-the-box-the-bash-compressor) suggest three useful choices for JIALAT. Group related evidence, keep a route to the original, and measure what actually reached the agent. JIALAT can select a view from the return type before the result becomes text. No command rewriting, extra model or new language keyword is necessary.

Apply these views **before** the general table and JSON defaults. Select them by trusted operation and result type. Never use text that merely looks like a successful test as authority to change a failed run.

| Operation | First view | Detail retained |
| --- | --- | --- |
| Search | Group consecutive hits by path and identical snippet. List every location. | Full hit records, versions and context |
| File listing | Group by directory when paths share a prefix. Include counts. | Individual path, size and version |
| Tests | Count passes. Show failures, assertions, process outcome and log reference. | Captured streams and typed failures |
| Lint and build diagnostics | Group by rule, file and exact message. Preserve severity and positions. | Each diagnostic and related span |
| Repetitive logs | Collapse consecutive identical lines with a repeat count. Preserve order. | Original line ranges |
| Git status and diff | Keep index and worktree separate. Show paths and hunk counts for oversized patches. | Full patch with access to each hunk |

One path and one snippet cover all five locations in this example.

```text
path / line:column	snippet
src/module0/parser.ts
  1:7,4:7,7:7,10:7,13:7	const value = parse(text)
```

Only choose grouping when it reduces the displayed payload. Keep all detail on the host. Omitted fields or collapsed evidence need an explicit expansion route, such as the session binding or a retained result reference. A model can request an unfiltered view of that result without executing the command again. Respect capture limits, redaction and access checks in every view. A failed filter falls back to original output within the presentation budget, with its real exit status. If the source itself was incomplete, mark it as such.
