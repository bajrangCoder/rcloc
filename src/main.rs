mod counter;
mod languages;
mod output;
mod walk;

use std::{
    collections::HashMap,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
    time::Instant,
};

use clap::{ColorChoice, Parser};

use crate::{
    languages::{LANGUAGES, registry},
    output::{Format, SortKey, View},
};

/// Count lines of code. Blazingly fast.
#[derive(Parser)]
#[command(version, about, color = ColorChoice::Auto)]
struct Cli {
    /// Files or directories to scan
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Output format
    #[arg(short, long, value_enum, default_value_t = Format::Table)]
    output: Format,

    /// Sort languages (and files) by this column
    #[arg(short, long, value_enum, default_value_t = SortKey::Code)]
    sort: SortKey,

    /// Show a per-file breakdown under each language
    #[arg(short, long)]
    files: bool,

    /// Show the N largest files (by the sort column)
    #[arg(short = 'n', long, value_name = "N", default_value_t = 0)]
    top: usize,

    /// Only count these languages (name or extension, comma separated)
    #[arg(short, long = "type", value_delimiter = ',', value_name = "LANG")]
    types: Vec<String>,

    /// Exclude paths matching a glob (repeatable), e.g. -e 'vendor' -e '*.min.js'
    #[arg(short, long, value_name = "GLOB")]
    exclude: Vec<String>,

    /// Include hidden files and directories
    #[arg(short = 'H', long)]
    hidden: bool,

    /// Don't respect .gitignore / .ignore files
    #[arg(short = 'u', long)]
    no_ignore: bool,

    /// Follow symbolic links
    #[arg(short = 'L', long)]
    follow: bool,

    /// Skip files larger than this many bytes (e.g. generated blobs)
    #[arg(long, value_name = "BYTES")]
    max_filesize: Option<u64>,

    /// Worker threads (0 = all cores)
    #[arg(short = 'j', long, default_value_t = 0)]
    threads: usize,

    /// Explain which files were skipped (binary/assets vs. unrecognised) and why
    #[arg(long, alias = "unknown")]
    skipped: bool,

    /// Disable colors
    #[arg(long)]
    no_color: bool,

    /// List supported languages and exit
    #[arg(long)]
    languages: bool,
}

fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(code) => code,
        // The reader went away (`rcloc | head`): nothing left to do.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rcloc: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> io::Result<ExitCode> {
    let reg = registry();

    if cli.languages {
        let mut out = io::stdout().lock();
        for l in LANGUAGES {
            let exts: Vec<_> = l
                .extensions
                .iter()
                .map(|e| format!(".{e}"))
                .chain(l.filenames.iter().map(|f| f.to_string()))
                .collect();
            writeln!(out, "{:<12} {}", l.name, exts.join(" "))?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    for p in &cli.paths {
        if !p.exists() {
            eprintln!("rcloc: '{}' does not exist", p.display());
            return Ok(ExitCode::from(2));
        }
    }

    let mut only = Vec::new();
    for t in &cli.types {
        match reg.find_by_name(t.trim()) {
            Some(id) => only.push(id),
            None => {
                eprintln!("rcloc: unknown language '{t}' (see --languages)");
                return Ok(ExitCode::from(2));
            }
        }
    }

    let opts = walk::Options {
        paths: cli.paths.clone(),
        hidden: cli.hidden,
        no_ignore: cli.no_ignore,
        follow: cli.follow,
        threads: cli.threads,
        excludes: cli.exclude.clone(),
        only,
        keep_files: cli.files || cli.top > 0,
        max_filesize: cli.max_filesize,
    };

    let start = Instant::now();
    let report = walk::run(&opts);
    let elapsed = start.elapsed();

    let stdout_tty = io::stdout().is_terminal();
    let color = cli.output == Format::Table
        && stdout_tty
        && !cli.no_color
        && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let width = std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(if stdout_tty { 120 } else { 100 });

    if cli.skipped {
        let mut out = io::stdout().lock();
        let mut section = |title: &str, why: &str, kinds: &HashMap<String, u64>| {
            let total: u64 = kinds.values().sum();
            writeln!(out, "\n{title}: {} files\n  {why}", output::group(total))?;
            for (k, n) in output::sorted_kinds(kinds) {
                writeln!(out, "{:>10}  {k}", output::group(n))?;
            }
            io::Result::Ok(())
        };
        section(
            "Binary / asset files",
            "Images, fonts, media, archives, compiled objects: not source code, skipped on purpose.",
            &report.binary_kinds,
        )?;
        section(
            "Unrecognised files",
            "No language rule matches these. Text formats here may deserve one; please open an issue.",
            &report.unknown_kinds,
        )?;
        for e in &report.errors {
            eprintln!("unreadable: {e}");
        }
        writeln!(out)?;
        return Ok(ExitCode::SUCCESS);
    }

    let view = View {
        report: &report,
        sort: cli.sort,
        per_file: cli.files,
        top: cli.top,
        color,
        elapsed,
        width,
    };
    output::render(&view, cli.output)?;
    Ok(ExitCode::SUCCESS)
}
