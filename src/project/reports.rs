// Treat summaries as evidence, not status. The caller always checks process
// exit, timeouts and completeness separately. Evidence is screened independently.
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};

type Counts = (u32, u32);
static START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^running ([0-9]+) tests?$").unwrap());
static RUST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^test result: (ok|FAILED)\. ([0-9]+) passed; ([0-9]+) failed; ",
        r"([0-9]+) ignored; ([0-9]+) measured; [0-9]+ filtered out; finished in [0-9.]+s$"
    ))
    .unwrap()
});
static RAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Ran ([0-9]+) tests? in [0-9.]+s$").unwrap());

pub(super) fn counts(stdout: &[u8], stderr: &[u8]) -> Option<Counts> {
    let out = std::str::from_utf8(stdout).ok()?;
    let err = std::str::from_utf8(stderr).ok()?;
    let json = out.trim_start().starts_with('{');
    let tap = out
        .lines()
        .any(|l| l.starts_with("# pass ") || l.starts_with("# fail "));
    let rust = out
        .lines()
        .any(|l| l.starts_with("test result: ") || START.is_match(l));
    let unittest = |s: &str| s.lines().any(|l| RAN.is_match(l));
    let py_out = unittest(out);
    let py_err = unittest(err);
    // Do not allow a second runner's success to mask an incomplete report.
    if [json, tap, rust, py_out, py_err]
        .into_iter()
        .filter(|x| *x)
        .count()
        != 1
    {
        return None;
    }
    if json {
        let data = crate::json::parse(stdout).ok()?;
        return Some((
            data["passed"].as_u64()?.try_into().ok()?,
            data["failed"].as_u64()?.try_into().ok()?,
        ));
    }
    if rust {
        return libtest(out);
    }
    if py_out || py_err {
        return python(if py_err { err } else { out });
    }
    let mut passed = None;
    let mut failed = None;
    for line in out.lines() {
        for (label, count) in [("# pass ", &mut passed), ("# fail ", &mut failed)] {
            if let Some(raw) = line.strip_prefix(label) {
                if count.is_some() {
                    return None;
                }
                *count = Some(raw.parse().ok()?);
            }
        }
    }
    Some((passed?, failed?))
}

// Cargo runs distinct test binaries in sequence. Require both boundaries
// of every suite. Ignored and measured cases are not passing tests.
fn libtest(text: &str) -> Option<Counts> {
    let mut active: Option<u32> = None;
    let mut passed = 0u32;
    let mut failed = 0u32;
    let mut complete = false;
    for line in text.lines() {
        if let Some(m) = START.captures(line) {
            if active.replace(m[1].parse().ok()?).is_some() {
                return None;
            }
        } else if line.starts_with("test result: ") {
            let m = RUST.captures(line)?;
            let p: u32 = m[2].parse().ok()?;
            let f: u32 = m[3].parse().ok()?;
            let ignored = m[4].parse().ok()?;
            let measured = m[5].parse().ok()?;
            if active.take()?
                != p.checked_add(f)?
                    .checked_add(ignored)?
                    .checked_add(measured)?
                || (&m[1] == "ok") != (f == 0)
            {
                return None;
            }
            passed = passed.checked_add(p)?;
            failed = failed.checked_add(f)?;
            complete = true;
        }
    }
    (complete && active.is_none()).then_some((passed, failed))
}

fn python(text: &str) -> Option<Counts> {
    let mut lines = text.lines().filter(|s| !s.is_empty()).rev();
    let status = lines.next()?;
    let ran = lines.next()?;
    if lines.any(|l| RAN.is_match(l)) {
        return None;
    }
    let total: u32 = RAN.captures(ran)?[1].parse().ok()?;
    if status == "OK" {
        return Some((total, 0));
    }
    let (outcome, details) = status.strip_suffix(')')?.split_once(" (")?;
    if !matches!(outcome, "OK" | "FAILED") {
        return None;
    }
    let mut failed = 0u32;
    let mut seen = BTreeSet::new();
    let mut passed = total;
    for item in details.split(", ") {
        let (kind, n) = item.split_once('=')?;
        if !seen.insert(kind) {
            return None;
        }
        let n: u32 = n.parse().ok()?;
        passed = passed.checked_sub(n)?;
        match kind {
            "errors" | "failures" | "unexpected successes" => failed = failed.checked_add(n)?,
            "skipped" | "expected failures" => (),
            _ => return None,
        }
    }
    ((outcome == "OK") == (failed == 0)).then_some((passed, failed))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cargo_requires_balanced_suites() {
        let first="running 3 tests\n..i\ntest result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 4 filtered out; finished in 0.00s\n";
        let last="running 1 test\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s\n";
        let all = format!("{first}{last}");
        assert_eq!(counts(all.as_bytes(), b""), Some((2, 1)));
        for broken in [
            format!("{first}running 1 test\n"),
            first.replace("3 tests", "1 test"),
            last.replace("FAILED", "ok"),
            format!("{first}# pass 1\n# fail 0"),
        ] {
            assert_eq!(counts(broken.as_bytes(), b""), None);
        }
    }
    #[test]
    fn unittest_requires_one_final_summary() {
        assert_eq!(
            counts(
                b"",
                b".s\r\nRan 2 tests in 0.001s\r\n\r\nOK (skipped=1)\r\n"
            ),
            Some((1, 0))
        );
        assert_eq!(counts(b"Ran 1 test in 0.000s\nOK", b""), Some((1, 0)));
        assert_eq!(counts(b"",b"Ran 5 tests in 0.010s\nFAILED (failures=1, errors=1, skipped=1, unexpected successes=1)"),Some((1,3)));
        for broken in [
            "OK",
            "Ran 1 test in 0.001s\nOK (skipped=2)",
            "Ran 1 test in 0.001s\nOK\nextra",
            "Ran 1 test in 0.001s\nOK (failures=1)",
            "Ran 1 test in 0.001s\nOK\nRan 1 test in 0.001s\nOK",
        ] {
            assert_eq!(counts(b"", broken.as_bytes()), None);
        }
    }
}
