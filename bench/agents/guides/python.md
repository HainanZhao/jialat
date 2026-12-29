Submit one complete Python program defining solve(client, args). The host supplies a typed Client and an arguments dictionary. Return a JSON-compatible value. Use the granted methods in the client catalog. Standard library computations are allowed. Access files, programs and providers only through the client.

Use client.json(path, schema) for checked input. Declare required record fields with typing.TypedDict. Supported schemas include str, bool, int, lists and required-field records. Missing or unexpected fields fail. Integers must fit signed 64 bits. Use None for absent values. Do not coerce strings to numbers.

Use ordinary Python string operations, comprehensions and loops. The client returns dictionaries and lists for structured data. Lists preserve input order. Use sorted for a stable ordering.

Use client.count for an exact search count and client.search for a preview with exclusions. Log pages expose lines, more and next. Set finished for completed files. Inspect complete and timedOut before reading command streams. Test status and exit code are distinct. Never retry a dispatched call whose completion is unknown. Return only the requested evidence. Let required failures propagate to the host.

The host supplies a fresh workspace for each execution. Keep output short. Do not print progress or diagnostic messages. Avoid accessing hidden files or unnecessary writes. The output directory, when granted, accepts new files without replacing existing ones.
