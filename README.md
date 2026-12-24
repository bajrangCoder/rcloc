# rcloc

A fast line counter for source code, written in Rust. It counts code, comment and blank lines in 176 languages, uses every CPU core and respects `.gitignore`.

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

## Install

```bash
cargo install --locked --git https://github.com/bajrangCoder/rcloc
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

- Exclude globs match relative to each path you pass, or as typed: `rcloc a b -e 'vendor/**'` skips both `vendor` folders, `-e b/vendor` only the second.
- Overlapping paths (`rcloc src src/main.rs`) are counted once.
- Images, archives and other binaries are skipped. The footer reports them along with any unrecognised text files; `--skipped` lists both by extension.

## Speed

| 6.4k files, 2.1M lines | Time |
| --- | ---: |
| rcloc | **0.08 s** |
| cloc 2.12 | 5.4 s |

Measured on an Apple M4 over all of `~/.cargo/registry/src` (`rcloc -u -H`, `cloc --skip-uniqueness`) with a warm file cache.

## How lines are counted

- **Blank:** only whitespace.
- **Comment:** comment text and no code. Python docstrings count as comments.
- **Code:** everything else, including code with a trailing comment.

Comment markers inside strings, raw strings, template literals and JavaScript regexes are ignored, and nested block comments are handled in languages that allow them.

Languages are detected by file name, then extension, then the `#!` line. Suffixes such as `.orig` and `.in` are ignored, so `config.h.in` is a C header.

## Adding a language

Languages live in [`languages.toml`](languages.toml), which is checked and compiled in at build time. Add an entry and rebuild:

```toml
[[language]]
name = "MyLang"
color = "#ff8800"
extends = "c"              # // and /* */ comments, "…" and '…' strings
extensions = ["ml2"]
shebangs = ["mylang"]
```

The comments at the top of the file describe every field and preset.

## Development

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

## License

[MIT](LICENSE)
