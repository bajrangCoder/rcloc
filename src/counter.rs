//! The line classifier: a single pass over raw bytes, no allocation.

use memchr::{memchr, memchr2};

use crate::languages::Language;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub files: u64,
    pub lines: u64,
    pub code: u64,
    pub comments: u64,
    pub blanks: u64,
    pub bytes: u64,
}

impl Stats {
    #[inline]
    pub fn add(&mut self, o: &Stats) {
        self.files += o.files;
        self.lines += o.lines;
        self.code += o.code;
        self.comments += o.comments;
        self.blanks += o.blanks;
        self.bytes += o.bytes;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Normal,
    /// Inside block comment `idx`, at nesting `depth`.
    Block {
        idx: u8,
        depth: u32,
    },
    /// Inside a doc-string comment (Python `"""` at line start).
    Doc {
        idx: u8,
    },
    /// Inside string literal `idx`.
    Str {
        idx: u8,
    },
}

#[inline(always)]
fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c)
}

#[inline(always)]
fn trim(line: &[u8]) -> &[u8] {
    let start = line.iter().position(|&b| !is_ws(b)).unwrap_or(line.len());
    let end = line
        .iter()
        .rposition(|&b| !is_ws(b))
        .map_or(start, |e| e + 1);
    &line[start..end.max(start)]
}

/// Iterate lines (without the `\n`). A trailing newline does not start an extra line.
#[inline(always)]
fn for_each_line(src: &[u8], mut f: impl FnMut(&[u8])) {
    let mut start = 0;
    while start < src.len() {
        match memchr(b'\n', &src[start..]) {
            Some(off) => {
                f(&src[start..start + off]);
                start += off + 1;
            }
            None => {
                f(&src[start..]);
                break;
            }
        }
    }
}

pub fn count(src: &[u8], lang: &Language, special: &[bool; 256]) -> Stats {
    let mut s = Stats {
        files: 1,
        bytes: src.len() as u64,
        ..Stats::default()
    };

    if lang.is_plain() {
        for_each_line(src, |line| {
            s.lines += 1;
            if trim(line).is_empty() {
                s.blanks += 1;
            } else {
                s.code += 1;
            }
        });
        return s;
    }

    let mut state = State::Normal;
    for_each_line(src, |line| {
        s.lines += 1;
        let t = trim(line);
        let mut continued = false;
        if t.is_empty() {
            s.blanks += 1;
        } else {
            let scan = scan_line(t, lang, special, &mut state);
            if scan.comment && !scan.code {
                s.comments += 1;
            } else {
                s.code += 1;
            }
            continued = scan.continued;
        }
        if let State::Str { idx } = state
            && !continued
            && !lang.quotes[idx as usize].multiline
        {
            state = State::Normal;
        }
    });
    s
}

struct Scan {
    code: bool,
    comment: bool,
    /// The line ends inside a string with an escaped newline (`"abc\`).
    continued: bool,
}

/// Scan one trimmed, non-empty line.
#[inline]
fn scan_line(t: &[u8], lang: &Language, special: &[bool; 256], state: &mut State) -> Scan {
    let mut code = false;
    let mut comment = false;
    let mut i = 0;

    // Fast path: plain code line with no token-starting bytes at all.
    if *state == State::Normal && !t.iter().any(|&b| special[b as usize]) {
        return Scan {
            code: true,
            comment: false,
            continued: false,
        };
    }

    if *state == State::Normal {
        for (k, (open, _)) in lang.doc.iter().enumerate() {
            if t.starts_with(open.as_bytes()) {
                *state = State::Doc { idx: k as u8 };
                comment = true;
                i = open.len();
                break;
            }
        }
    }

    'outer: while i < t.len() {
        match *state {
            State::Str { idx } => {
                code = true;
                let q = &lang.quotes[idx as usize];
                let close = q.close.as_bytes();
                let rest = &t[i..];
                let hit = if q.escape {
                    memchr2(close[0], b'\\', rest)
                } else {
                    memchr(close[0], rest)
                };
                let Some(off) = hit else { break };
                i += off;
                if q.escape && t[i] == b'\\' {
                    i += 2;
                } else if t[i..].starts_with(close) {
                    i += close.len();
                    *state = State::Normal;
                } else {
                    i += 1;
                }
            }
            State::Block { idx, depth } => {
                comment = true;
                let (open, close) = lang.block[idx as usize];
                let (open, close) = (open.as_bytes(), close.as_bytes());
                let rest = &t[i..];
                let hit = if lang.nested {
                    memchr2(close[0], open[0], rest)
                } else {
                    memchr(close[0], rest)
                };
                let Some(off) = hit else { break };
                i += off;
                if t[i..].starts_with(close) {
                    i += close.len();
                    *state = if depth <= 1 {
                        State::Normal
                    } else {
                        State::Block {
                            idx,
                            depth: depth - 1,
                        }
                    };
                } else if lang.nested && t[i..].starts_with(open) {
                    i += open.len();
                    *state = State::Block {
                        idx,
                        depth: depth + 1,
                    };
                } else {
                    i += 1;
                }
            }
            State::Doc { idx } => {
                comment = true;
                let close = lang.doc[idx as usize].1.as_bytes();
                match memchr::memmem::find(&t[i..], close) {
                    Some(off) => {
                        i += off + close.len();
                        *state = State::Normal;
                    }
                    None => break,
                }
            }
            State::Normal => {
                let b = t[i];
                if !special[b as usize] {
                    code |= !is_ws(b);
                    i += 1;
                    continue;
                }
                if b == b'/'
                    && lang.regex
                    && regex_allowed(&t[..i])
                    && let Some(len) = regex_len(&t[i..])
                {
                    code = true;
                    i += len;
                    continue;
                }
                let rest = &t[i..];
                for lit in lang.literals {
                    if rest.starts_with(lit.as_bytes()) {
                        code = true;
                        i += lit.len();
                        continue 'outer;
                    }
                }
                for (k, (open, _)) in lang.block.iter().enumerate() {
                    if rest.starts_with(open.as_bytes()) {
                        comment = true;
                        *state = State::Block {
                            idx: k as u8,
                            depth: 1,
                        };
                        i += open.len();
                        continue 'outer;
                    }
                }
                for l in lang.line {
                    if rest.starts_with(l.as_bytes()) {
                        comment = true;
                        break 'outer;
                    }
                }
                for (k, q) in lang.quotes.iter().enumerate() {
                    if rest.starts_with(q.open.as_bytes()) {
                        code = true;
                        *state = State::Str { idx: k as u8 };
                        i += q.open.len();
                        continue 'outer;
                    }
                }
                code = true;
                i += 1;
            }
        }
    }
    Scan {
        code,
        comment,
        // Only an escape on the last byte moves past the end of the line.
        continued: i > t.len(),
    }
}

/// Whether a `/` after `before` starts a regex (rather than a division),
/// judged from the previous significant token.
fn regex_allowed(before: &[u8]) -> bool {
    let Some(end) = before.iter().rposition(|&b| !is_ws(b)) else {
        return true;
    };
    let last = before[end];
    if !(last.is_ascii_alphanumeric() || last == b'_' || last == b'$') {
        return !matches!(last, b')' | b']' | b'}' | b'"' | b'\'' | b'`');
    }
    let start = before[..=end]
        .iter()
        .rposition(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'$'))
        .map_or(0, |p| p + 1);
    matches!(
        &before[start..=end],
        b"return"
            | b"typeof"
            | b"case"
            | b"in"
            | b"of"
            | b"yield"
            | b"await"
            | b"void"
            | b"delete"
            | b"else"
            | b"do"
            | b"instanceof"
            | b"new"
            | b"throw"
    )
}

/// Length of a regex literal starting at `s[0] == '/'`, if it closes on this line.
fn regex_len(s: &[u8]) -> Option<usize> {
    if matches!(s.get(1), Some(b'/' | b'*') | None) {
        return None;
    }
    let mut j = 1;
    let mut class = false;
    while j < s.len() {
        match s[j] {
            b'\\' => j += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(j + 1),
            _ => {}
        }
        j += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::{LANGUAGES, registry};

    fn run(lang: &str, src: &str) -> (u64, u64, u64, u64) {
        let reg = registry();
        let id = reg.find_by_name(lang).unwrap() as usize;
        let s = count(src.as_bytes(), &LANGUAGES[id], &reg.special[id]);
        (s.lines, s.code, s.comments, s.blanks)
    }

    #[test]
    fn rust_basics() {
        let src = "// c\nfn main() { // trailing\n\n    /* block\n   still */ let x = 1;\n}\n";
        assert_eq!(run("Rust", src), (6, 3, 2, 1));
    }

    #[test]
    fn nested_and_strings() {
        let src =
            "/* a /* b */ still */\nlet s = \"/* not a comment\";\nlet c = '\"';\nlet y = 2;\n";
        assert_eq!(run("Rust", src), (4, 3, 1, 0));
        let src = "let s = \"multi\n// inside string\n\";\n";
        assert_eq!(run("Rust", src), (3, 3, 0, 0));
        let src = "let r = r#\"has \" quote /*\"#;\n// real\n";
        assert_eq!(run("Rust", src), (2, 1, 1, 0));
    }

    #[test]
    fn python_docstrings() {
        let src = "def f():\n    \"\"\"Doc\n    more\n    \"\"\"\n    x = \"\"\"str\n# not comment\n\"\"\"\n    # real\n";
        assert_eq!(run("Python", src), (8, 4, 4, 0));
    }

    #[test]
    fn c_string_with_comment_markers() {
        let src = "char *u = \"http://x\"; /* c */\nchar q = '\"'; // c\n";
        assert_eq!(run("C", src), (2, 2, 0, 0));
    }

    #[test]
    fn string_continued_with_backslash() {
        let src = "char *s = \"a\\\n// in string\\\r\n/* still\";\n// real\n";
        assert_eq!(run("C", src), (4, 3, 1, 0));
        // An escaped backslash, or a blank line, ends an unclosed string.
        assert_eq!(run("C", "x = \"a\\\\\n// real\n"), (2, 1, 1, 0));
        assert_eq!(run("C", "x = \"a\\\n\n// real\n"), (3, 1, 1, 1));
    }

    #[test]
    fn no_trailing_newline_and_crlf() {
        assert_eq!(run("Go", "a\r\n\r\n// b"), (3, 1, 1, 1));
        assert_eq!(run("Go", ""), (0, 0, 0, 0));
    }

    #[test]
    fn lua_block_before_line() {
        let src = "--[[ block\nstill ]] x = 1\n-- line\n";
        assert_eq!(run("Lua", src), (3, 1, 2, 0));
    }

    #[test]
    fn js_regex_literals() {
        let src = "x.replace(/```[\\s\\S]*?```/g, ' ') // c\n// real\nconst y = a / b / c; // div\nconst r = /[/*]/; /* c */\n";
        assert_eq!(run("JavaScript", src), (4, 3, 1, 0));
    }

    #[test]
    fn swift() {
        let src = "/* outer /* inner */ still */\nlet s = \"\"\"\n// in string\n\"\"\"\n// real\n\nfunc f() {}\n";
        assert_eq!(run("Swift", src), (7, 4, 2, 1));
    }

    #[test]
    fn shebang() {
        let reg = registry();
        let id = reg
            .detect_shebang(b"#!/usr/bin/env python3.12\nprint(1)")
            .unwrap();
        assert_eq!(LANGUAGES[id as usize].name, "Python");
        let id = reg.detect_shebang(b"#!/bin/bash -e\n").unwrap();
        assert_eq!(LANGUAGES[id as usize].name, "Shell");
    }
}
