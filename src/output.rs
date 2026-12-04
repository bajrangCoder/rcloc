//! Renderers: a colored terminal table plus JSON, CSV and Markdown.

use std::{
    fmt::Write as _,
    io::{self, Write},
    time::Duration,
};

use clap::ValueEnum;

use crate::{
    counter::Stats,
    languages::{LANGUAGES, LangId},
    walk::{FileStat, Report},
};

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum Format {
    Table,
    Json,
    Csv,
    Markdown,
}

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum SortKey {
    Code,
    Lines,
    Comments,
    Blanks,
    Files,
    Bytes,
    Name,
}

pub struct View<'a> {
    pub report: &'a Report,
    pub sort: SortKey,
    pub per_file: bool,
    pub top: usize,
    pub color: bool,
    pub elapsed: Duration,
    pub width: usize,
}

fn key(s: &Stats, k: SortKey) -> u64 {
    match k {
        SortKey::Code | SortKey::Name => s.code,
        SortKey::Lines => s.lines,
        SortKey::Comments => s.comments,
        SortKey::Blanks => s.blanks,
        SortKey::Files => s.files,
        SortKey::Bytes => s.bytes,
    }
}

impl View<'_> {
    /// Languages that had at least one file, sorted.
    fn rows(&self) -> Vec<(LangId, Stats)> {
        let mut rows: Vec<_> = self
            .report
            .langs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.files > 0)
            .map(|(i, s)| (i as LangId, *s))
            .collect();
        if self.sort == SortKey::Name {
            rows.sort_by_key(|(id, _)| LANGUAGES[*id as usize].name.to_ascii_lowercase());
        } else {
            rows.sort_by(|a, b| {
                key(&b.1, self.sort)
                    .cmp(&key(&a.1, self.sort))
                    .then(a.0.cmp(&b.0))
            });
        }
        rows
    }

    fn total(&self) -> Stats {
        let mut t = Stats::default();
        for s in &self.report.langs {
            t.add(s);
        }
        t
    }

    fn files_of(&self, id: LangId) -> Vec<&FileStat> {
        let mut v: Vec<_> = self.report.files.iter().filter(|f| f.lang == id).collect();
        self.sort_files(&mut v);
        v
    }

    fn sort_files(&self, v: &mut [&FileStat]) {
        if self.sort == SortKey::Name {
            v.sort_by(|a, b| a.path.cmp(&b.path));
        } else {
            v.sort_by(|a, b| {
                key(&b.stats, self.sort)
                    .cmp(&key(&a.stats, self.sort))
                    .then(a.path.cmp(&b.path))
            });
        }
    }
}

pub fn render(view: &View, format: Format) -> io::Result<()> {
    let out = match format {
        Format::Table => table(view),
        Format::Json => json(view),
        Format::Csv => csv(view),
        Format::Markdown => markdown(view),
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()
}

// ───────────────────────────── formatting helpers ─────────────────────────────

pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn human(n: f64) -> String {
    match n {
        n if n >= 1e9 => format!("{:.1}B", n / 1e9),
        n if n >= 1e6 => format!("{:.1}M", n / 1e6),
        n if n >= 1e3 => format!("{:.1}k", n / 1e3),
        n => format!("{n:.0}"),
    }
}

fn bytes(n: u64) -> String {
    let n = n as f64;
    match n {
        n if n >= 1024.0 * 1024.0 * 1024.0 => format!("{:.1} GiB", n / (1024.0 * 1024.0 * 1024.0)),
        n if n >= 1024.0 * 1024.0 => format!("{:.1} MiB", n / (1024.0 * 1024.0)),
        n if n >= 1024.0 => format!("{:.1} KiB", n / 1024.0),
        n => format!("{n:.0} B"),
    }
}

fn duration(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1000.0 {
        format!("{ms:.1}ms")
    } else {
        format!("{:.2}s", ms / 1000.0)
    }
}

struct Paint {
    on: bool,
}

impl Paint {
    fn wrap(&self, code: &str, s: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    fn bold(&self, s: &str) -> String {
        self.wrap("1", s)
    }
    fn dim(&self, s: &str) -> String {
        self.wrap("2", s)
    }
    fn rgb(&self, (r, g, b): (u8, u8, u8), s: &str) -> String {
        // Lift very dark brand colors so they stay visible on dark terminals.
        let lum = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000;
        let (r, g, b) = if lum < 70 {
            let lift = |c: u8| c.saturating_add(90);
            (lift(r), lift(g), lift(b))
        } else {
            (r, g, b)
        };
        self.wrap(&format!("38;2;{r};{g};{b}"), s)
    }
}

/// Visible width of a string, ignoring ANSI escapes.
fn vis_len(s: &str) -> usize {
    let mut n = 0;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            esc = c != 'm';
        } else if c == '\x1b' {
            esc = true;
        } else {
            n += 1;
        }
    }
    n
}

fn pad_left(s: &str, w: usize) -> String {
    format!("{}{s}", " ".repeat(w.saturating_sub(vis_len(s))))
}

fn pad_right(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(vis_len(s))))
}

/// Display a path without a leading `./`.
fn show_path(p: &std::path::Path) -> String {
    p.strip_prefix(".").unwrap_or(p).display().to_string()
}

fn truncate_path(p: &str, w: usize) -> String {
    let n = p.chars().count();
    if n <= w || w < 4 {
        return p.to_string();
    }
    let tail: String = p.chars().skip(n - (w - 1)).collect();
    format!("…{tail}")
}

fn bar(frac: f64, width: usize) -> String {
    const PARTS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let eighths = (frac.clamp(0.0, 1.0) * (width * 8) as f64).round() as usize;
    let mut s = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        s.push(PARTS[eighths % 8]);
    }
    s
}

// ───────────────────────────────── table ─────────────────────────────────

fn table(v: &View) -> String {
    let p = Paint { on: v.color };
    let rows = v.rows();
    let total = v.total();
    let mut o = String::new();

    if rows.is_empty() {
        let _ = writeln!(o, "{} no recognised source files found", p.dim("rcloc:"));
        footer(v, &p, &total, &mut o);
        return o;
    }

    let name_w = rows
        .iter()
        .map(|(id, _)| LANGUAGES[*id as usize].name.len())
        .max()
        .unwrap_or(0)
        .max(8)
        + 2;
    let num_w = group(total.lines).len().max(8) + 2;
    let cols = ["Files", "Lines", "Code", "Comments", "Blanks"];
    let table_w = 2 + name_w + num_w * cols.len();
    let bar_w = v.width.saturating_sub(table_w + 10).min(24);
    let show_bar = bar_w >= 6;
    let full_w = table_w + if show_bar { bar_w + 9 } else { 0 };
    let rule = p.dim(&"─".repeat(full_w));

    // Header
    let _ = writeln!(o);
    let mut h = format!("  {}", p.bold(&pad_right("Language", name_w)));
    for c in cols {
        h += &p.bold(&pad_left(c, num_w));
    }
    if show_bar {
        h += &format!("   {}", p.bold("Code share"));
    }
    let _ = writeln!(o, "{h}");
    let _ = writeln!(o, "{rule}");

    let num = |n: u64, w: usize, p: &Paint| {
        let s = group(n);
        if n == 0 {
            p.dim(&pad_left(&s, w))
        } else {
            pad_left(&s, w)
        }
    };

    for (id, s) in &rows {
        let lang = &LANGUAGES[*id as usize];
        let dot = p.rgb(lang.color, "●");
        let _ = write!(o, "{dot} {}", pad_right(lang.name, name_w));
        let _ = write!(o, "{}", num(s.files, num_w, &p));
        let _ = write!(o, "{}", num(s.lines, num_w, &p));
        let _ = write!(o, "{}", p.bold(&num(s.code, num_w, &p)));
        let _ = write!(o, "{}", num(s.comments, num_w, &p));
        let _ = write!(o, "{}", num(s.blanks, num_w, &p));
        if show_bar {
            let frac = if total.code == 0 {
                0.0
            } else {
                s.code as f64 / total.code as f64
            };
            let b = p.rgb(lang.color, &pad_right(&bar(frac, bar_w), bar_w));
            let _ = write!(o, "   {b} {}", p.dim(&format!("{:>5.1}%", frac * 100.0)));
        }
        let _ = writeln!(o);

        if v.per_file {
            let files = v.files_of(*id);
            let pw = name_w + num_w - 2;
            for f in files {
                let path = truncate_path(&show_path(&f.path), pw - 2);
                let _ = write!(o, "  {}", p.dim(&pad_right(&format!("  {path}"), pw)));
                let _ = write!(o, "{}", p.dim(&pad_left("", 2)));
                for n in [
                    f.stats.lines,
                    f.stats.code,
                    f.stats.comments,
                    f.stats.blanks,
                ] {
                    let _ = write!(o, "{}", p.dim(&pad_left(&group(n), num_w)));
                }
                let _ = writeln!(o);
            }
        }
    }

    let _ = writeln!(o, "{rule}");
    let mut t = format!("  {}", p.bold(&pad_right("Total", name_w)));
    for n in [
        total.files,
        total.lines,
        total.code,
        total.comments,
        total.blanks,
    ] {
        t += &p.bold(&pad_left(&group(n), num_w));
    }
    if show_bar && total.lines > 0 {
        // Composition of all lines: code / comments / blanks.
        let seg = |n: u64| ((n as f64 / total.lines as f64) * bar_w as f64).round() as usize;
        let (c, m) = (seg(total.code), seg(total.comments));
        let b = bar_w.saturating_sub(c + m);
        t += &format!(
            "   {}{}{}",
            p.wrap("32", &"█".repeat(c)),
            p.wrap("36", &"█".repeat(m)),
            p.dim(&"░".repeat(b))
        );
    }
    let _ = writeln!(o, "{t}");
    let _ = writeln!(o, "{rule}");

    if v.top > 0 {
        top_files(v, &p, &mut o);
    }
    footer(v, &p, &total, &mut o);
    o
}

fn top_files(v: &View, p: &Paint, o: &mut String) {
    let mut files: Vec<_> = v.report.files.iter().collect();
    v.sort_files(&mut files);
    files.truncate(v.top);
    if files.is_empty() {
        return;
    }
    let path_w = v.width.saturating_sub(40).clamp(30, 90);
    let _ = writeln!(o, "\n  {}", p.bold(&format!("Top {} files", files.len())));
    for (i, f) in files.iter().enumerate() {
        let lang = &LANGUAGES[f.lang as usize];
        let path = truncate_path(&show_path(&f.path), path_w);
        let _ = writeln!(
            o,
            "  {} {} {}  {} {}",
            p.dim(&format!("{:>3}.", i + 1)),
            p.rgb(lang.color, "●"),
            pad_right(&path, path_w),
            p.bold(&pad_left(&group(f.stats.code), 9)),
            p.dim("code"),
        );
    }
}

fn footer(v: &View, p: &Paint, total: &Stats, o: &mut String) {
    let secs = v.elapsed.as_secs_f64().max(1e-9);
    let mut parts = vec![
        format!(
            "{} in {}",
            p.bold(&bytes(total.bytes)),
            p.bold(&duration(v.elapsed))
        ),
        format!("{} files/s", human(total.files as f64 / secs)),
        format!("{} lines/s", human(total.lines as f64 / secs)),
    ];
    if total.lines > 0 {
        let doc = total.comments as f64 / (total.code + total.comments).max(1) as f64;
        parts.push(format!("{:.1}% comment density", doc * 100.0));
    }
    let _ = writeln!(
        o,
        "\n  {} {}",
        p.wrap("32", "⚡"),
        parts.join(&p.dim("  ·  "))
    );

    let r = v.report;
    let line = |o: &mut String, text: String| {
        let _ = writeln!(o, "     {}", p.dim(&text));
    };
    if r.binary > 0 {
        line(
            o,
            format!(
                "skipped {} binary/asset {} (images, fonts, archives, ...), not source code: {}",
                group(r.binary),
                plural(r.binary, "file"),
                summarize_kinds(&r.binary_kinds, 4)
            ),
        );
    }
    if r.unknown > 0 {
        line(
            o,
            format!(
                "skipped {} unrecognised {}: {}  (details: rcloc --skipped)",
                group(r.unknown),
                plural(r.unknown, "file"),
                summarize_kinds(&r.unknown_kinds, 4)
            ),
        );
    }
    if !r.errors.is_empty() {
        let n = r.errors.len() as u64;
        line(
            o,
            format!("skipped {} unreadable {}", group(n), plural(n, "file")),
        );
    }
    let _ = writeln!(o);
}

fn plural(n: u64, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

/// Skipped-file kinds, most common first.
pub fn sorted_kinds(kinds: &std::collections::HashMap<String, u64>) -> Vec<(&str, u64)> {
    let mut v: Vec<_> = kinds.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v
}

/// `29 .webp, 17 .png, 7 .woff2, +5 more`
fn summarize_kinds(kinds: &std::collections::HashMap<String, u64>, max: usize) -> String {
    let sorted = sorted_kinds(kinds);
    let mut parts: Vec<_> = sorted
        .iter()
        .take(max)
        .map(|(k, n)| format!("{} {k}", group(*n)))
        .collect();
    if sorted.len() > max {
        parts.push(format!("+{} more", sorted.len() - max));
    }
    parts.join(", ")
}

// ───────────────────────────── machine formats ─────────────────────────────

fn json_str(s: &str, o: &mut String) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
}

fn json_stats(s: &Stats, o: &mut String) {
    let _ = write!(
        o,
        "\"files\":{},\"lines\":{},\"code\":{},\"comments\":{},\"blanks\":{},\"bytes\":{}",
        s.files, s.lines, s.code, s.comments, s.blanks, s.bytes
    );
}

fn json(v: &View) -> String {
    let mut o = String::from("{\"languages\":[");
    for (i, (id, s)) in v.rows().iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        o.push_str("{\"name\":");
        json_str(LANGUAGES[*id as usize].name, &mut o);
        o.push(',');
        json_stats(s, &mut o);
        if v.per_file {
            o.push_str(",\"reports\":[");
            for (j, f) in v.files_of(*id).iter().enumerate() {
                if j > 0 {
                    o.push(',');
                }
                o.push_str("{\"path\":");
                json_str(&show_path(&f.path), &mut o);
                o.push(',');
                json_stats(&f.stats, &mut o);
                o.push('}');
            }
            o.push(']');
        }
        o.push('}');
    }
    o.push_str("],\"total\":{");
    json_stats(&v.total(), &mut o);
    let r = v.report;
    let _ = writeln!(
        o,
        "}},\"skipped\":{{\"unrecognised\":{},\"binary\":{},\"unreadable\":{}}},\"elapsed_ms\":{:.3}}}",
        r.unknown,
        r.binary,
        r.errors.len(),
        v.elapsed.as_secs_f64() * 1000.0
    );
    o
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn csv(v: &View) -> String {
    let mut o = String::new();
    if v.per_file {
        o.push_str("language,path,lines,code,comments,blanks,bytes\n");
        for (id, _) in v.rows() {
            for f in v.files_of(id) {
                let s = f.stats;
                let _ = writeln!(
                    o,
                    "{},{},{},{},{},{},{}",
                    csv_field(LANGUAGES[id as usize].name),
                    csv_field(&show_path(&f.path)),
                    s.lines,
                    s.code,
                    s.comments,
                    s.blanks,
                    s.bytes
                );
            }
        }
        return o;
    }
    o.push_str("language,files,lines,code,comments,blanks,bytes\n");
    let row = |name: &str, s: &Stats, o: &mut String| {
        let _ = writeln!(
            o,
            "{},{},{},{},{},{},{}",
            csv_field(name),
            s.files,
            s.lines,
            s.code,
            s.comments,
            s.blanks,
            s.bytes
        );
    };
    for (id, s) in v.rows() {
        row(LANGUAGES[id as usize].name, &s, &mut o);
    }
    row("Total", &v.total(), &mut o);
    o
}

fn markdown(v: &View) -> String {
    let mut o = String::from("| Language | Files | Lines | Code | Comments | Blanks |\n");
    o.push_str("|:---|---:|---:|---:|---:|---:|\n");
    for (id, s) in v.rows() {
        let _ = writeln!(
            o,
            "| {} | {} | {} | {} | {} | {} |",
            LANGUAGES[id as usize].name,
            group(s.files),
            group(s.lines),
            group(s.code),
            group(s.comments),
            group(s.blanks)
        );
    }
    let t = v.total();
    let _ = writeln!(
        o,
        "| **Total** | **{}** | **{}** | **{}** | **{}** | **{}** |",
        group(t.files),
        group(t.lines),
        group(t.code),
        group(t.comments),
        group(t.blanks)
    );
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
        assert_eq!(group(1234567), "1,234,567");
    }
}
