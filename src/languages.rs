//! Language definitions and file → language detection.
//!
//! Coverage is modelled on the tree-sitter grammar ecosystem
//! extension registry: anything with a grammar there should be countable here.

use std::{borrow::Cow, collections::HashMap, path::Path, sync::OnceLock};

/// A string literal delimiter. Comment markers inside strings are ignored.
#[derive(Debug)]
pub struct Quote {
    pub open: &'static str,
    pub close: &'static str,
    /// Backslash escapes the next byte.
    pub escape: bool,
    /// The literal may continue onto following lines.
    pub multiline: bool,
}

#[derive(Debug)]
pub struct Language {
    pub name: &'static str,
    /// RGB color used for the language marker in the terminal table.
    pub color: (u8, u8, u8),
    pub line: &'static [&'static str],
    pub block: &'static [(&'static str, &'static str)],
    /// Block comments nest (Rust, Swift, Haskell, OCaml, ...).
    pub nested: bool,
    pub quotes: &'static [Quote],
    /// Block comments that only count when they open a line (Python docstrings).
    pub doc: &'static [(&'static str, &'static str)],
    /// Tokens consumed verbatim as code, e.g. Rust's `'"'` char literal.
    pub literals: &'static [&'static str],
    /// `/.../` regex literals (JavaScript family): comment and quote markers inside are ignored.
    pub regex: bool,
    /// Extensions, lowercase, without the dot. May be compound (`blade.php`).
    pub extensions: &'static [&'static str],
    /// Exact file names, lowercase.
    pub filenames: &'static [&'static str],
    /// Interpreter names recognised in a `#!` line.
    pub shebangs: &'static [&'static str],
}

impl Language {
    /// True when the language has no comment or string syntax at all.
    pub fn is_plain(&self) -> bool {
        self.line.is_empty()
            && self.block.is_empty()
            && self.quotes.is_empty()
            && self.doc.is_empty()
            && self.literals.is_empty()
    }
}

// LANGUAGES, PREFIXES, WRAPPER_SUFFIXES and BINARY_EXTS, generated from
// `languages.toml` by build.rs.
include!(concat!(env!("OUT_DIR"), "/languages.rs"));

pub type LangId = u16;

/// Precomputed lookup structures, built once per process.
pub struct Registry {
    by_ext: HashMap<&'static str, LangId>,
    by_name: HashMap<&'static str, LangId>,
    by_shebang: HashMap<&'static str, LangId>,
    prefixes: Vec<(&'static str, Option<&'static str>, LangId)>,
    binary: HashMap<&'static str, ()>,
    /// For each language, which bytes can start a comment/string token.
    pub special: Vec<[bool; 256]>,
}

pub fn registry() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| {
        let mut by_ext = HashMap::new();
        let mut by_name = HashMap::new();
        let mut by_shebang = HashMap::new();
        let mut special = Vec::with_capacity(LANGUAGES.len());
        for (id, lang) in LANGUAGES.iter().enumerate() {
            let id = id as LangId;
            for e in lang.extensions {
                by_ext.insert(*e, id);
            }
            for n in lang.filenames {
                by_name.insert(*n, id);
            }
            for s in lang.shebangs {
                by_shebang.insert(*s, id);
            }
            let mut table = [false; 256];
            let firsts = lang
                .line
                .iter()
                .chain(lang.literals)
                .chain(lang.block.iter().map(|(o, _)| o))
                .chain(lang.quotes.iter().map(|q| &q.open));
            for tok in firsts {
                table[tok.as_bytes()[0] as usize] = true;
            }
            special.push(table);
        }
        let id_of = |name: &str| {
            LANGUAGES
                .iter()
                .position(|l| l.name == name)
                .expect("prefix language exists") as LangId
        };
        let prefixes = PREFIXES.iter().map(|&(p, e, l)| (p, e, id_of(l))).collect();
        let binary = BINARY_EXTS.iter().map(|e| (*e, ())).collect();
        Registry {
            by_ext,
            by_name,
            by_shebang,
            prefixes,
            binary,
            special,
        }
    })
}

/// Result of path-based detection.
#[derive(Debug, PartialEq, Eq)]
pub enum Detect {
    Lang(LangId),
    /// No extension: may still be identified by a shebang line.
    MaybeShebang,
    /// Known non-source format (image, archive, object file, ...).
    Binary,
    Unknown,
}

impl Registry {
    pub fn detect(&self, path: &Path) -> Detect {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return Detect::Unknown;
        };
        let lname: Cow<str> = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(name.to_ascii_lowercase())
        } else {
            Cow::Borrowed(name)
        };
        self.detect_name(&lname, true)
    }

    fn detect_name(&self, name: &str, unwrap: bool) -> Detect {
        if let Some(&id) = self.by_name.get(name) {
            return Detect::Lang(id);
        }
        let dot = name.rfind('.').filter(|&d| d > 0);
        let ext = dot.map(|d| &name[d + 1..]);

        for &(prefix, need_ext, id) in &self.prefixes {
            if name.starts_with(prefix) && (need_ext.is_none() || need_ext == ext) {
                return Detect::Lang(id);
            }
        }

        let Some(dot) = dot else {
            return Detect::MaybeShebang;
        };
        let ext = &name[dot + 1..];

        // Compound extension, e.g. `blade.php`, `tftest.hcl`.
        if let Some(prev) = name[..dot].rfind('.')
            && let Some(&id) = self.by_ext.get(&name[prev + 1..])
        {
            return Detect::Lang(id);
        }
        if let Some(&id) = self.by_ext.get(ext) {
            return Detect::Lang(id);
        }
        if self.binary.contains_key(ext) {
            return Detect::Binary;
        }
        if unwrap && WRAPPER_SUFFIXES.contains(&ext) {
            return match self.detect_name(&name[..dot], false) {
                Detect::MaybeShebang => Detect::Unknown,
                d => d,
            };
        }
        Detect::Unknown
    }

    /// Identify a language from a `#!` first line, e.g. `#!/usr/bin/env python3`.
    pub fn detect_shebang(&self, content: &[u8]) -> Option<LangId> {
        let rest = content.strip_prefix(b"#!")?;
        let end = memchr::memchr(b'\n', rest).unwrap_or(rest.len()).min(256);
        let line = std::str::from_utf8(&rest[..end]).ok()?;
        let mut words = line.split_whitespace();
        let mut prog = words.next()?.rsplit('/').next()?;
        if prog == "env" {
            prog = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
        }
        if let Some(&id) = self.by_shebang.get(prog) {
            return Some(id);
        }
        // python3.12 → python3 → python
        let trimmed = prog.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        self.by_shebang.get(trimmed).copied()
    }

    pub fn find_by_name(&self, name: &str) -> Option<LangId> {
        LANGUAGES
            .iter()
            .position(|l| l.name.eq_ignore_ascii_case(name))
            .map(|i| i as LangId)
            .or_else(|| self.by_ext.get(name.to_ascii_lowercase().as_str()).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_of(path: &str) -> Option<&'static str> {
        match registry().detect(Path::new(path)) {
            Detect::Lang(id) => Some(LANGUAGES[id as usize].name),
            _ => None,
        }
    }

    #[test]
    fn no_duplicate_extensions_or_names() {
        let mut seen = HashMap::new();
        for l in LANGUAGES {
            for e in l.extensions {
                assert!(
                    e.chars().all(|c| !c.is_ascii_uppercase()),
                    "{e} must be lowercase"
                );
                if let Some(prev) = seen.insert(format!("ext:{e}"), l.name) {
                    panic!("extension .{e} claimed by both {prev} and {}", l.name);
                }
            }
            for f in l.filenames {
                assert!(
                    f.chars().all(|c| !c.is_ascii_uppercase()),
                    "{f} must be lowercase"
                );
                if let Some(prev) = seen.insert(format!("name:{f}"), l.name) {
                    panic!("filename {f} claimed by both {prev} and {}", l.name);
                }
            }
        }
        let mut names = std::collections::HashSet::new();
        for l in LANGUAGES {
            assert!(names.insert(l.name), "duplicate language {}", l.name);
            assert!(
                !l.extensions.is_empty() || !l.filenames.is_empty(),
                "{} is undetectable",
                l.name
            );
        }
    }

    #[test]
    fn detection() {
        // Mainstream languages that must never drop out of languages.toml.
        for (file, lang) in [
            ("a.c", "C"),
            ("a.cpp", "C++"),
            ("a.cs", "C#"),
            ("a.go", "Go"),
            ("a.java", "Java"),
            ("a.js", "JavaScript"),
            ("a.ts", "TypeScript"),
            ("a.kt", "Kotlin"),
            ("a.swift", "Swift"),
            ("a.py", "Python"),
            ("a.rb", "Ruby"),
            ("a.php", "PHP"),
            ("a.dart", "Dart"),
            ("a.scala", "Scala"),
            ("a.m", "Objective-C"),
            ("a.lua", "Lua"),
            ("a.sh", "Shell"),
            ("a.sql", "SQL"),
            ("a.html", "HTML"),
            ("a.css", "CSS"),
            ("a.json", "JSON"),
            ("a.yaml", "YAML"),
            ("a.toml", "TOML"),
            ("a.md", "Markdown"),
            ("a.zig", "Zig"),
            ("a.ex", "Elixir"),
            ("a.hs", "Haskell"),
            ("a.ml", "OCaml"),
            ("a.r", "R"),
        ] {
            assert_eq!(name_of(file), Some(lang), "{file}");
        }
        assert_eq!(name_of("src/main.rs"), Some("Rust"));
        assert_eq!(name_of("Makefile"), Some("Makefile"));
        assert_eq!(name_of("Dockerfile.dev"), Some("Dockerfile"));
        assert_eq!(name_of("LICENSE-MIT"), Some("License"));
        assert_eq!(name_of("Cargo.toml.orig"), Some("TOML"));
        assert_eq!(name_of("config.h.in"), Some("C Header"));
        assert_eq!(name_of("Makefile.in"), Some("Makefile"));
        assert_eq!(name_of("welcome.blade.php"), Some("Blade"));
        assert_eq!(name_of("index.php"), Some("PHP"));
        assert_eq!(name_of(".gitignore"), Some("Ignore"));
        assert_eq!(name_of(".env.production"), Some("Dotenv"));
        assert_eq!(name_of("requirements-dev.txt"), Some("Pip Requirements"));
        assert_eq!(name_of("notes.txt"), Some("Plain Text"));
        assert_eq!(name_of("BUILD.bazel"), Some("Starlark"));
        assert_eq!(name_of("go.mod"), Some("Go Module"));
        assert_eq!(name_of("App.TSX"), Some("TypeScript"));
        assert_eq!(registry().detect(Path::new("logo.PNG")), Detect::Binary);
        assert_eq!(registry().detect(Path::new("run")), Detect::MaybeShebang);
        assert_eq!(registry().detect(Path::new("weird.zzzz")), Detect::Unknown);
    }
}
