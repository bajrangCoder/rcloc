//! Compiles `languages.toml` into static Rust tables (`$OUT_DIR/languages.rs`).
//!
//! Doing this at build time keeps the runtime free of any parsing: the
//! language table is plain static data, exactly as if it were written by hand.
//! Mistakes in the TOML (typos, unknown presets, two languages claiming one
//! extension) fail the build with a message pointing at the offending entry.

use std::{
    collections::{HashMap, HashSet},
    env,
    fmt::Write as _,
    fs,
    path::Path,
};

use toml::{Table, Value};

const SRC: &str = "languages.toml";
const SYNTAX_FIELDS: &[&str] = &["line", "block", "nested", "quotes", "doc", "regex"];
const LANG_FIELDS: &[&str] = &[
    "name",
    "color",
    "extends",
    "line",
    "block",
    "nested",
    "quotes",
    "doc",
    "literals",
    "regex",
    "extensions",
    "filenames",
    "shebangs",
];

fn fail(msg: impl std::fmt::Display) -> ! {
    // A panic in build.rs is shown verbatim by cargo, which is what we want.
    panic!("\n\n  {SRC}: {msg}\n");
}

fn strings(v: Option<&Value>, ctx: &str) -> Vec<String> {
    match v {
        None => vec![],
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .unwrap_or_else(|| fail(format!("{ctx}: expected a list of strings")))
                    .to_string()
            })
            .collect(),
        Some(_) => fail(format!("{ctx}: expected a list of strings")),
    }
}

fn pairs(v: Option<&Value>, ctx: &str) -> Vec<(String, String)> {
    let Some(v) = v else { return vec![] };
    let msg = format!("{ctx}: expected a list of [\"open\", \"close\"] pairs");
    v.as_array()
        .unwrap_or_else(|| fail(&msg))
        .iter()
        .map(|p| match p.as_array().map(|a| a.as_slice()) {
            Some([Value::String(a), Value::String(b)]) => (a.clone(), b.clone()),
            _ => fail(&msg),
        })
        .collect()
}

fn boolean(v: Option<&Value>, ctx: &str) -> bool {
    match v {
        None => false,
        Some(Value::Boolean(b)) => *b,
        Some(_) => fail(format!("{ctx}: expected true or false")),
    }
}

struct Quote {
    open: String,
    close: String,
    escape: bool,
    multiline: bool,
}

fn quotes(v: Option<&Value>, ctx: &str) -> Vec<Quote> {
    let Some(v) = v else { return vec![] };
    let arr = v
        .as_array()
        .unwrap_or_else(|| fail(format!("{ctx}: `quotes` must be a list")));
    arr.iter()
        .map(|q| match q {
            Value::String(s) => Quote {
                open: s.clone(),
                close: s.clone(),
                escape: true,
                multiline: false,
            },
            Value::Table(t) => {
                for k in t.keys() {
                    if !["open", "close", "escape", "multiline"].contains(&k.as_str()) {
                        fail(format!("{ctx}: unknown quote field `{k}`"));
                    }
                }
                let open = t
                    .get("open")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| fail(format!("{ctx}: quote needs `open`")))
                    .to_string();
                let close = t
                    .get("close")
                    .and_then(Value::as_str)
                    .map_or_else(|| open.clone(), str::to_string);
                let escape = t.get("escape").is_none_or(|e| boolean(Some(e), ctx));
                let multiline = boolean(t.get("multiline"), ctx);
                Quote {
                    open,
                    close,
                    escape,
                    multiline,
                }
            }
            _ => fail(format!(
                "{ctx}: a quote is a string or {{ open, close, escape, multiline }}"
            )),
        })
        .collect()
}

fn color(v: Option<&Value>, ctx: &str) -> (u8, u8, u8) {
    let Some(v) = v else { return (160, 160, 160) };
    let s = v.as_str().unwrap_or("");
    let hex = s
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
    let Some(h) = hex else {
        fail(format!("{ctx}: color must look like \"#rrggbb\", got {v}"))
    };
    let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap();
    (c(0), c(2), c(4))
}

fn lit_list(v: &[String]) -> String {
    format!(
        "&[{}]",
        v.iter()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn lit_pairs(v: &[(String, String)]) -> String {
    format!(
        "&[{}]",
        v.iter()
            .map(|(a, b)| format!("({a:?}, {b:?})"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn main() {
    println!("cargo:rerun-if-changed={SRC}");
    println!("cargo:rerun-if-changed=build.rs");

    let text = fs::read_to_string(SRC).unwrap_or_else(|e| fail(e));
    let root: Table = text.parse().unwrap_or_else(|e| fail(e));

    let presets: HashMap<String, Table> = match root.get("preset") {
        Some(Value::Table(t)) => t
            .iter()
            .map(|(k, v)| {
                let t = v
                    .as_table()
                    .unwrap_or_else(|| fail(format!("preset `{k}` must be a table")))
                    .clone();
                for f in t.keys() {
                    if !SYNTAX_FIELDS.contains(&f.as_str()) {
                        fail(format!(
                            "preset `{k}`: unknown field `{f}` (allowed: {})",
                            SYNTAX_FIELDS.join(", ")
                        ));
                    }
                }
                (k.clone(), t)
            })
            .collect(),
        _ => HashMap::new(),
    };

    let langs = root
        .get("language")
        .and_then(Value::as_array)
        .unwrap_or_else(|| fail("no [[language]] entries"));

    let mut out = String::from("// @generated by build.rs from languages.toml. Do not edit.\n\n");
    out += "pub static LANGUAGES: &[Language] = &[\n";

    let mut names = HashSet::new();
    let mut exts: HashMap<String, String> = HashMap::new();
    let mut files: HashMap<String, String> = HashMap::new();

    for (i, l) in langs.iter().enumerate() {
        let t = l
            .as_table()
            .unwrap_or_else(|| fail(format!("language #{} is not a table", i + 1)));
        let name = t
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_else(|| fail(format!("language #{} has no `name`", i + 1)))
            .to_string();
        let ctx = format!("language \"{name}\"");
        for k in t.keys() {
            if !LANG_FIELDS.contains(&k.as_str()) {
                fail(format!(
                    "{ctx}: unknown field `{k}` (allowed: {})",
                    LANG_FIELDS.join(", ")
                ));
            }
        }
        if !names.insert(name.clone()) {
            fail(format!("{ctx} is defined twice"));
        }

        // Language fields win over the preset's.
        let preset = match t.get("extends") {
            None => None,
            Some(Value::String(p)) => Some(presets.get(p).unwrap_or_else(|| {
                let mut known: Vec<_> = presets.keys().cloned().collect();
                known.sort();
                fail(format!(
                    "{ctx}: unknown preset `{p}` (known: {})",
                    known.join(", ")
                ))
            })),
            Some(_) => fail(format!("{ctx}: `extends` must be a preset name")),
        };
        let get = |k: &str| t.get(k).or_else(|| preset.and_then(|p| p.get(k)));

        let extensions = strings(t.get("extensions"), &ctx);
        let filenames = strings(t.get("filenames"), &ctx);
        if extensions.is_empty() && filenames.is_empty() {
            fail(format!(
                "{ctx} needs at least one of `extensions` or `filenames`"
            ));
        }
        for e in &extensions {
            if e.starts_with('.') || e.chars().any(|c| c.is_ascii_uppercase()) {
                fail(format!(
                    "{ctx}: extension \"{e}\" must be lowercase and without a leading dot"
                ));
            }
            if let Some(prev) = exts.insert(e.clone(), name.clone()) {
                fail(format!(
                    "extension \"{e}\" is claimed by both \"{prev}\" and \"{name}\""
                ));
            }
        }
        for f in &filenames {
            if f.chars().any(|c| c.is_ascii_uppercase()) {
                fail(format!("{ctx}: file name \"{f}\" must be lowercase"));
            }
            if let Some(prev) = files.insert(f.clone(), name.clone()) {
                fail(format!(
                    "file name \"{f}\" is claimed by both \"{prev}\" and \"{name}\""
                ));
            }
        }

        let (r, g, b) = color(t.get("color"), &ctx);
        let qs = quotes(get("quotes"), &ctx);
        let line = strings(get("line"), &ctx);
        let block = pairs(get("block"), &ctx);
        let literals = strings(t.get("literals"), &ctx);
        for tok in line
            .iter()
            .chain(&literals)
            .chain(block.iter().flat_map(|(a, b)| [a, b]))
        {
            if tok.is_empty() {
                fail(format!("{ctx}: empty comment or literal token"));
            }
        }

        let _ = writeln!(
            out,
            "    Language {{ name: {name:?}, color: ({r}, {g}, {b}), line: {}, block: {}, nested: {}, quotes: &[{}], doc: {}, literals: {}, regex: {}, extensions: {}, filenames: {}, shebangs: {} }},",
            lit_list(&line),
            lit_pairs(&block),
            boolean(get("nested"), &ctx),
            qs.iter()
                .map(|q| format!(
                    "Quote {{ open: {:?}, close: {:?}, escape: {}, multiline: {} }}",
                    q.open, q.close, q.escape, q.multiline
                ))
                .collect::<Vec<_>>()
                .join(", "),
            lit_pairs(&pairs(get("doc"), &ctx)),
            lit_list(&literals),
            boolean(get("regex"), &ctx),
            lit_list(&extensions),
            lit_list(&filenames),
            lit_list(&strings(t.get("shebangs"), &ctx)),
        );
    }
    out += "];\n\n";

    // ── detection rules ──
    let det = root
        .get("detection")
        .and_then(Value::as_table)
        .cloned()
        .unwrap_or_default();
    for k in det.keys() {
        if !["wrapper_suffixes", "binary_extensions", "prefix"].contains(&k.as_str()) {
            fail(format!("[detection]: unknown field `{k}`"));
        }
    }
    let _ = writeln!(
        out,
        "const WRAPPER_SUFFIXES: &[&str] = {};",
        lit_list(&strings(
            det.get("wrapper_suffixes"),
            "[detection] wrapper_suffixes"
        ))
    );
    let binary = strings(
        det.get("binary_extensions"),
        "[detection] binary_extensions",
    );
    for b in &binary {
        if let Some(lang) = exts.get(b) {
            fail(format!(
                "binary extension \"{b}\" is also an extension of \"{lang}\""
            ));
        }
    }
    let _ = writeln!(out, "const BINARY_EXTS: &[&str] = {};", lit_list(&binary));

    out += "const PREFIXES: &[(&str, Option<&str>, &str)] = &[\n";
    for p in det
        .get("prefix")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let t = p
            .as_table()
            .unwrap_or_else(|| fail("[[detection.prefix]] must be a table"));
        let field = |k: &str| t.get(k).and_then(Value::as_str);
        let prefix = field("prefix").unwrap_or_else(|| fail("[[detection.prefix]] needs `prefix`"));
        let lang = field("language")
            .unwrap_or_else(|| fail(format!("prefix \"{prefix}\" needs `language`")));
        if !names.contains(lang) {
            fail(format!(
                "prefix \"{prefix}\" points at unknown language \"{lang}\""
            ));
        }
        let _ = writeln!(out, "    ({prefix:?}, {:?}, {lang:?}),", field("extension"));
    }
    out += "];\n";

    let dest = Path::new(&env::var("OUT_DIR").unwrap()).join("languages.rs");
    fs::write(dest, out).unwrap();
}
