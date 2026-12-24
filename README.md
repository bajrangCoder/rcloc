# rcloc

**Count lines of code, fast.** `rcloc` is a modern alternative to [cloc](https://github.com/AlDanial/cloc), written in Rust. It counts code, comment and blank lines for 176 languages. It uses every CPU core, respects your `.gitignore`, and shows the results in a clear, colored table.

```
  Language         Files     Lines      Code  Comments    Blanks   Code share
─────────────────────────────────────────────────────────────────────────────────────────────────
● JavaScript         298    47,236    40,734     2,083     4,419   █████████████▊            57.2%
● JSON                36    13,159    13,159         0         0   ████▍                     18.5%
● SCSS                45    13,611    11,632        61     1,918   ███▉                      16.3%
● XML                  8     3,708     3,705         0         3   █▎                         5.2%
● Markdown             6       424       267         0       157   ▏                          0.4%
● TypeScript           2       166       142        11        13                              0.2%
─────────────────────────────────────────────────────────────────────────────────────────────────
  Total              408    81,845    72,128     2,163     7,554   ██████████████████████░░
─────────────────────────────────────────────────────────────────────────────────────────────────

  ⚡ 2.9 MiB in 16.2ms  ·  25.2k files/s  ·  5.1M lines/s  ·  2.9% comment density
     skipped 78 binary/asset files (images, fonts, archives, ...), not source code: 29 .webp, 17 .png, 7 .woff2, 6 .jpg, +7 more
```

## Why rcloc

|                               | rcloc        | cloc         |
| ----------------------------- | ------------ | ------------ |
| 16k files, 6.2M lines (Rust + TOML) | **0.33 s** | 25.9 s |
| Respects `.gitignore`         | yes          | only with `--vcs=git` |
| Comment markers inside strings | ignored     | can start a false comment |

The timings above were measured on a 348 MB `~/.cargo/registry/src` on an Apple Silicon Mac, with a warm file cache. On the crates checked, rcloc's Rust counts match cloc's line for line (`cloc --skip-uniqueness`).

Where the two tools disagree, rcloc is usually the one that's right. For example, cloc reads `app.use('/api/*path')` as the start of a block comment and counts the following 257 lines as comments. rcloc knows the `/*` is inside a string.

### How it's fast

- **Parallel walk:** each worker thread walks part of the tree with the `ignore` crate (the walker behind ripgrep) and keeps its own totals. The totals are combined once at the end, so threads never wait on a shared lock while counting.
- **Byte-level scanning, no allocation per line:** each file is read into a reused buffer and scanned as raw bytes. `memchr` finds line ends and jumps through string literals and comment blocks.
- **Quick skip for plain code lines:** a 256-entry lookup table per language marks which bytes can start a comment or string. Lines with none of those bytes are counted as code without being parsed.
- **Binaries are never read:** images, fonts, archives and object files are recognised by extension and skipped. Anything else containing a NUL byte in its first 8 KiB is treated as binary, the same check git uses.
- **No parsing at runtime:** `languages.toml` is compiled into static tables by `build.rs`. The release build uses whole-program optimisation (`lto = "fat"`, `codegen-units = 1`).

## Install

```bash
cargo install --path .
```

Or build it yourself:

```bash
cargo build --release
./target/release/rcloc
```

## Usage

```bash
rcloc                          # current directory
rcloc src tests                # several paths
rcloc -n 10                    # also show the 10 largest files
rcloc -f                       # per-file breakdown under each language
rcloc -t rust,ts               # only some languages (name or extension)
rcloc -e vendor -e '*.min.js'  # exclude globs
rcloc -s comments              # sort by any column: code, lines, comments, blanks, files, bytes, name
rcloc -o json | jq .total      # machine-readable output: json, csv, markdown
rcloc --skipped                # what was skipped and why
rcloc --languages              # every supported language and its extensions
```

| Flag | Meaning |
| --- | --- |
| `-o, --output <FMT>` | `table` (default), `json`, `csv`, `markdown` |
| `-s, --sort <KEY>` | `code` (default), `lines`, `comments`, `blanks`, `files`, `bytes`, `name` |
| `-f, --files` | Per-file breakdown (also adds per-file rows to JSON and CSV) |
| `-n, --top <N>` | Show the N largest files |
| `-t, --type <LANG>` | Only count these languages, comma separated |
| `-e, --exclude <GLOB>` | Exclude matching paths (repeatable) |
| `-H, --hidden` | Include hidden files such as `.github/` and `.env` |
| `-u, --no-ignore` | Don't respect `.gitignore` / `.ignore` |
| `-L, --follow` | Follow symbolic links |
| `--max-filesize <BYTES>` | Skip files larger than this |
| `-j, --threads <N>` | Worker threads (default: all cores) |
| `--skipped` | List skipped files by extension |
| `--no-color` | Plain output (also honours `NO_COLOR`) |

Exclude globs match relative to each path you pass (`rcloc a b -e 'vendor/**'` skips both `a/vendor` and `b/vendor`) or as typed (`-e b/vendor` skips only that one). Overlapping paths (`rcloc src src/main.rs`) are counted once.

Colors are only used when writing to a terminal. Piped output is always plain.

### Skipped files

The footer says what was left out, so nothing goes missing silently:

- **binary/asset files** are images, fonts, media, archives and compiled objects. They are not source code and are skipped on purpose.
- **unrecognised files** are text files that no language rule matches, usually test fixtures (`.snap`, `.stderr`) or data. Run `rcloc --skipped` to see them by extension. If one of them is a real language, adding it takes a few lines of TOML (see below).

### How lines are classified

- **Blank:** only whitespace.
- **Comment:** contains comment text and no code. This includes every non-blank line inside a block comment.
- **Code:** anything else. A line with code and a trailing comment counts as code, as in cloc and tokei.

The scanner tracks state from one line to the next. It understands:

- strings that span lines, such as Rust strings, JS template literals and Python triple quotes
- Rust raw strings like `r#"…"#`
- block comments that nest (Rust, Swift, Haskell, OCaml, …)
- Python docstrings, which count as comments
- JavaScript regex literals, so `/[/*]/` is not a comment

### Language detection

Detection tries these rules in order:

1. **Exact file name:** `Makefile`, `Dockerfile`, `go.mod`, `.gitignore`.
2. **Name prefix:** `LICENSE-MIT`, `Dockerfile.dev`, `requirements-dev.txt`, `.env.production`.
3. **Compound extension:** `.blade.php`, `.tftest.hcl`.
4. **Extension.**
5. **Known binary extension:** the file is skipped without being read.
6. **Wrapper suffix:** `.orig`, `.in`, `.example` and similar are stripped and detection runs again. So `Cargo.toml.orig` is TOML and `config.h.in` is a C header.
7. **`#!` line** for files without an extension: `#!/usr/bin/env python3` is Python.

## Adding a language

Every language is defined in [`languages.toml`](languages.toml). Add an entry and rebuild:

```toml
[[language]]
name = "MyLang"
color = "#ff8800"
extends = "c"              # inherit // and /* */ comments plus "…" and '…' strings
extensions = ["ml2"]
filenames = ["mylangfile"]
shebangs = ["mylang"]
```

Presets: `c`, `c-nested`, `hash`, `python`, `haskell`, `lisp`, `xml`, `js`. Any syntax field set on the language overrides the preset's:

```toml
[[language]]
name = "Lua"
line = ["--"]
block = [["--[[", "]]"]]
quotes = [{ open = "[[", close = "]]", escape = false, multiline = true }, "\"", "'"]
extensions = ["lua"]
```

The build checks the file. It fails with a clear message for unknown fields (typos), unknown presets, two languages claiming the same extension or file name, or an extension that is also on the binary list:

```
languages.toml: language "Zig": unknown field `extension` (allowed: name, color, extends, …)
```

The same file also holds the detection rules: binary extensions, wrapper suffixes and name prefixes, under `[detection]`.

## Development

```bash
cargo test                     # classifier, detection, table-integrity and CLI tests
cargo clippy --all-targets
cargo build --release
```

| File | What it does |
| --- | --- |
| `languages.toml` | Language definitions and detection rules |
| `build.rs` | Checks `languages.toml` and generates static Rust tables from it |
| `src/languages.rs` | Detection: file name, prefix, extension, wrapper suffix, `#!` line |
| `src/counter.rs` | The line classifier, a single pass over bytes |
| `src/walk.rs` | Parallel directory walk and per-thread totals |
| `src/output.rs` | Table, JSON, CSV and Markdown output |
| `src/main.rs` | Command-line options |
| `tests/cli.rs` | End-to-end tests of the built binary |

## Roadmap

- Report generated files and lockfiles separately (`package-lock.json`, `*.min.js`, files marked `@generated`)
- Git-aware counts: `--diff main..HEAD` for added and removed lines per language, `--since 30d`
- Group by directory (`--by-dir 2`) or by owner from CODEOWNERS
- Complexity score and COCOMO cost estimate
- A cache keyed on file size and modification time, plus `--watch` for a live view
- Count embedded languages: `<script>` and `<style>` in HTML, Vue and Svelte; code blocks in Markdown
- User-level `~/.config/rcloc/languages.toml` loaded at runtime, for private languages
