// Scan only as far as the next label. Each comment or literal is consumed
// once, including when several labels are inside the same region.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Language {
    Go,
    Python,
    Rust,
    TypeScript,
}

pub(super) struct Lexer<'a> {
    bytes: &'a [u8],
    lang: Language,
    next: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(text: &'a str, lang: Language) -> Self {
        Self {
            bytes: text.as_bytes(),
            lang,
            next: 0,
        }
    }

    pub(super) fn code_at(&mut self, at: usize) -> bool {
        while self.next < at {
            self.next += self.advance(&self.bytes[self.next..], 0);
        }
        self.next == at
    }

    fn advance(&self, s: &[u8], depth: usize) -> usize {
        use Language::*;
        match (self.lang, s) {
            (Python, [b'#', ..]) | (Rust | Go | TypeScript, [b'/', b'/', ..]) => {
                s.iter().position(|&b| b == b'\n').unwrap_or(s.len())
            }
            (Rust | Go | TypeScript, [b'/', b'*', ..]) => block(s, self.lang == Rust),
            (Rust, [b'r', b'#', ..]) => {
                let hashes = s[1..].iter().take_while(|&&b| b == b'#').count();
                if s.get(1 + hashes) != Some(&b'"') {
                    return 1; // raw identifier
                }
                let mut end = 2 + hashes;
                while end < s.len() {
                    if s[end] == b'"' && s[end + 1..].starts_with(&s[1..1 + hashes]) {
                        return end + 1 + hashes;
                    }
                    end += 1;
                }
                s.len()
            }
            (Rust, [b'r', b'"', ..]) => 1 + quoted(&s[1..], 1, false),
            // Rust lifetimes do not start character literals.
            (Rust, [b'\'', c, ..])
                if (c.is_ascii_alphabetic() || *c == b'_') && s.get(2) != Some(&b'\'') =>
            {
                1
            }
            (Python, [b'\'' | b'"', ..]) => {
                let prefix = &self.bytes[..self.bytes.len() - s.len()];
                let width = if s.starts_with(b"\"\"\"") || s.starts_with(b"'''") {
                    3
                } else {
                    1
                };
                if matches!(prefix, [.., b'f' | b'F'] | [.., b'f' | b'F', b'r' | b'R']) {
                    self.interpolated(s, width, depth)
                } else {
                    quoted(s, width, true)
                }
            }
            (Go, [b'`', ..]) => quoted(s, 1, false),
            (TypeScript, [b'`', ..]) => self.interpolated(s, 1, depth),
            (TypeScript, [b'/', ..]) => {
                let prefix = &self.bytes[..self.bytes.len() - s.len()];
                let mut rev = prefix.iter().rev().skip_while(|b| b.is_ascii_whitespace());
                match rev.next() {
                    None
                    | Some(b'=' | b'(' | b'[' | b'{' | b',' | b':' | b'!' | b'?' | b';' | b'>') => {
                        regex_literal(s)
                    }
                    _ => 1,
                }
            }
            (_, [b'\'' | b'"', ..]) => quoted(s, 1, true),
            _ => 1,
        }
    }
    // Treat an interpolated string as a single non-code region. Scan its
    // nested expressions only to find the real closing quote. At excessive
    // nesting or a missing delimiter, keep the remainder in non-code mode.
    fn interpolated(&self, s: &[u8], width: usize, depth: usize) -> usize {
        if depth >= 32 {
            return s.len();
        }
        let python = self.lang == Language::Python;
        let mut i = width;
        let mut braces = 0usize;
        while i < s.len() {
            let tail = &s[i..];
            if braces != 0 {
                match s[i] {
                    b'{' => braces += 1,
                    b'}' => braces -= 1,
                    _ => {
                        i += self.advance(tail, depth + 1);
                        continue;
                    }
                }
                i += 1;
            } else if tail.starts_with(&s[..width]) {
                return i + width;
            } else if s[i] == b'\\' || (python && tail.starts_with(b"{{")) {
                i += 2;
            } else if python && s[i] == b'{' {
                braces = 1;
                i += 1;
            } else if !python && tail.starts_with(b"${") {
                braces = 1;
                i += 2;
            } else {
                i += 1;
            }
        }
        s.len()
    }
}

fn regex_literal(s: &[u8]) -> usize {
    let mut class = false;
    let mut i = 1;
    while i < s.len() {
        match s[i] {
            b'\r' | b'\n' => return i,
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return i + 1,
            _ => (),
        }
        i += 1;
    }
    s.len()
}

fn block(s: &[u8], nested: bool) -> usize {
    let mut depth = 1;
    let mut i = 2;
    while i + 1 < s.len() {
        match &s[i..i + 2] {
            b"/*" if nested => depth += 1,
            b"*/" => {
                depth -= 1;
                if depth == 0 {
                    return i + 2;
                }
            }
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    s.len()
}

fn quoted(s: &[u8], width: usize, escapes: bool) -> usize {
    let mut i = width;
    while i < s.len() {
        if escapes && s[i] == b'\\' {
            i += 2;
        } else if s[i..].starts_with(&s[..width]) {
            return i + width;
        } else {
            i += 1;
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::{Language::*, Lexer};

    #[test]
    fn resumes_after_literals_and_comments() {
        for (language, source) in [
            (Python, "'''token token'''\nself.token = token"),
            (Python, r#"f"{show("token")}: token" + self.token + token"#),
            (
                TypeScript,
                "/* token */ `outer ${`token`}`; this.token = token",
            ),
            (
                TypeScript,
                "const x = /[\"/]/; 'token token'; this.token = token",
            ),
            (Rust, "/* /* token */ token */ self.token = token;"),
            (Rust, "r###\"token \"## token\"###; self.token = token;"),
            (Go, "`token\ntoken`\nx.token = token"),
            (Go, "// token token\nctx.token = token"),
        ] {
            let mut lexer = Lexer::new(source, language);
            let result: Vec<_> = source
                .match_indices("token")
                .map(|(i, _)| lexer.code_at(i))
                .collect();
            assert_eq!(result, [false, false, true, true], "{source}");
        }
    }

    #[test]
    fn ambiguous_or_deeply_nested_templates_fail_closed() {
        for s in [
            "`literal ${".repeat(64),
            "/* unfinished".to_owned(),
            "'open".to_owned(),
        ] {
            let source = format!("{s}\nconfig.password = example");
            let mut lexer = Lexer::new(&source, TypeScript);
            assert!(!lexer.code_at(source.find("password").unwrap()));
        }
    }
}
