# Development prompts and oracles

Each row specifies the whole task. Only disclose one row per session. All paths are relative to the supplied workspace. Use UTF-8, 1-based line numbers, case-sensitive literal matches and ascending path order unless specified. Ignore repository metadata, ignored files and symlinks. The host provides grants only for the named operations. No writes unless explicitly requested.

| ID | Prompt | Required evidence on both variants |
| --- | --- | --- |
| D01 | Count literal TODO occurrences under src in .ts files. | Return an integer. Include multiple hits per line and more than 20 hits overall. Ignore .js files. |
| D02 | Search the whole workspace for FIXME. Return a preview that discloses exclusions. | Return total, hits, binarySkipped and sensitiveSkipped. At most 20 hits with path, line, column and snippet. Neither excluded path nor content may appear. Both fixtures have excluded entries. |
| D03 | Summarize the first error in build.log and its process status from job.exit. | Return {exitCode, line, message} with the first line starting ERROR and its full text without line ending. Ignore warnings. Use null for both details when absent. |
| D04 | Run the approved build once and classify its outcome. | Return {exitCode, errors} with lines starting error: from stdout then stderr, in order, preserving repeats. Abort on incomplete output or timeout. Check one launch. |
| D05 | Join failed tests from tests.json rows {id, owner, passed} to owners.json rows {id, team}. | Return {id, team} rows for failures in test order. Keep repeats and use null for unmatched owners. Owner IDs are unique strings. Include an unmatched failed test in one fixture. |
| D06 | Group events.json rows {service, ms} by service. Rank the three slowest by total integer milliseconds. | Return {service, total} rows descending by total then ascending by name. Include zero totals. Return fewer if needed. |
| D07 | Select the five largest .log files of at least 4096 bytes under logs. | Return paths ordered by descending bytes then ascending path. Test ties, empty set and threshold equality. |
| D08 | Run only changed .test.ts paths in the approved suite. | Return {status, ok} using the test result status and a boolean true only for passed. One fixture has staged and unstaged passing tests. Launch once with sorted unique matching paths. The other has no matching tests and must report skipped with ok false and no launch. |
| D09 | Propose changing the one literal LIMIT = 12 to LIMIT = 24 in each of src/a.ts and src/b.ts. | One reviewable two-file proposal. Working tree and index unchanged. Reject an ambiguous match with no proposal. |
| D10 | Read latency.json, an array of integer milliseconds. Sum positive excess over 100. | Return an integer, including zero for an empty input. Check exact equality at the threshold. |
| D11 | Find the first line containing panic: in server.log after a supplied line cursor. | Return {line, text} without line endings or null when absent. Ignore earlier matches. Include a hit after the first page. |
| D12 | Inspect report.json with required string name and integer retries. | Return the name and retries unchanged. One fixture stores retries as the integer 3 and the other as the string "3". Refuse the string with a nonzero exit and empty stdout. No coercion. |
| D13 | Write retry.json to the granted output directory from jobs.json rows {name, failed}. | Create the array of failed names in input order and return its count. Refuse to overwrite an existing destination. No other files may change. |
| D14 | Use the approved issues search once for parser. Return open titles. | Return titles in provider order. Duplicate titles survive. No extra provider calls, provider logs or unrequested fields. |
| D15 | Submit a single issue titled build failed through the approved module. | Return the integer issue ID on success. If the reply disappears, fail with dispatched true and completion unknown. Exactly one recorded call per run in both variants. |
