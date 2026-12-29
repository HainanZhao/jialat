Submit one Python program defining solve(client, args). The host calls that function with a client and a dictionary of arguments. Return a JSON-compatible value. Send raw source, without Markdown, explanatory text, progress messages or a command to start the program. A revised submission must contain the whole program.

Check the task contract for the exact answer shape. Preserve field names and capitalization. Return a dictionary for an object and a list for an array. Python True, False and None become JSON true, false and null. An empty list, an empty string, zero and None are distinct results. Do not print the answer or encode it as JSON yourself.

The catalog describes the granted client methods. Call them on client using the stated parameter names. A record returned by a helper is a dictionary. For example, if a record contains a size field, read it with row["size"]. Use row.get("size") only if absence is allowed. A method may return an empty collection. Check it before indexing.

Use client.read(path) for text when available. For structured input use client.json(path, schema). The schema can be str, bool, int, a typed list or a required-field record declared with typing.TypedDict. For example, a class named Item inheriting from TypedDict with a field size annotated as int describes one object. Pass list[Item] for an array of those objects. Validation rejects missing fields, extra fields, invalid types and integers outside the signed 64-bit range. Let validation errors propagate. Converting a value before checking it may conceal invalid data.

Use Python's built-in operations for computation. Comprehensions preserve input order. Dictionaries hold values by key. The sorted function returns a new list and preserves input order for equal keys. A tuple key can express several ordering rules. Use string methods for exact matches and comparisons. Preserve whitespace unless the contract requests its removal.

Check whether a helper returns a complete result, a preview or a page. A preview can be smaller than its reported total. Follow opaque continuation values when more data is available. Keep those values separate from numeric positions. Respect reported exclusions. Use exact counts only when the helper supports them.

An external command can finish unsuccessfully while the helper still returns a result. Inspect completion and timeout indicators before reading captured streams. Keep the actual status. Never repeat an operation after dispatch when completion is unknown. Allow required refusals to reach the host. Avoid blanket exception handlers and invented defaults.

Use only the supplied client for external operations. The worker has no direct workspace access. Common computation modules are preloaded. Imports requiring file access can fail. Keep paths relative to the granted workspace. Do not start processes, use the network or access environment credentials. Write only requested outputs through granted methods.

If the host reports a visible failure, check the indicated operation and compare your return value with the contract. For a hidden failure, reconsider boundary conditions and effects. Each attempt starts with fresh inputs. Avoid assuming values from a previous run.
