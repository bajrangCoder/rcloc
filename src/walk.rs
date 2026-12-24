//! Parallel directory walk: every worker thread reads and counts files
//! independently into its own accumulator; accumulators are merged once at the end.

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ignore::{
    DirEntry, WalkBuilder, WalkState,
    overrides::{Override, OverrideBuilder},
};

use crate::{
    counter::{self, Stats},
    languages::{Detect, LANGUAGES, LangId, registry},
};

pub struct FileStat {
    pub path: PathBuf,
    pub lang: LangId,
    pub stats: Stats,
}

pub struct Options {
    pub paths: Vec<PathBuf>,
    pub hidden: bool,
    pub no_ignore: bool,
    pub follow: bool,
    pub threads: usize,
    pub excludes: Vec<String>,
    /// Restrict to these languages (empty = all).
    pub only: Vec<LangId>,
    pub keep_files: bool,
    pub max_filesize: Option<u64>,
}

#[derive(Default)]
pub struct Report {
    pub langs: Vec<Stats>,
    pub files: Vec<FileStat>,
    pub unknown: u64,
    /// Unrecognised files by extension (or file name).
    pub unknown_kinds: HashMap<String, u64>,
    /// Binary / asset files (images, fonts, archives, ...), skipped on purpose.
    pub binary: u64,
    pub binary_kinds: HashMap<String, u64>,
    pub errors: Vec<String>,
}

impl Report {
    fn new() -> Self {
        Report {
            langs: vec![Stats::default(); LANGUAGES.len()],
            ..Default::default()
        }
    }

    fn merge(&mut self, mut o: Report) {
        for (a, b) in self.langs.iter_mut().zip(&o.langs) {
            a.add(b);
        }
        self.files.append(&mut o.files);
        self.unknown += o.unknown;
        for (k, n) in o.unknown_kinds.drain() {
            *self.unknown_kinds.entry(k).or_default() += n;
        }
        self.binary += o.binary;
        for (k, n) in o.binary_kinds.drain() {
            *self.binary_kinds.entry(k).or_default() += n;
        }
        self.errors.append(&mut o.errors);
    }
}

/// Per-thread worker; merges into the shared report when the walker drops it.
struct Worker<'a> {
    local: Report,
    buf: Vec<u8>,
    shared: Arc<Mutex<Report>>,
    opts: &'a Options,
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        let local = std::mem::take(&mut self.local);
        self.shared.lock().unwrap().merge(local);
    }
}

impl Worker<'_> {
    fn note_unknown(&mut self, path: &Path) {
        self.local.unknown += 1;
        *self.local.unknown_kinds.entry(kind(path)).or_default() += 1;
    }

    fn note_binary(&mut self, path: &Path) {
        self.local.binary += 1;
        *self.local.binary_kinds.entry(kind(path)).or_default() += 1;
    }

    fn visit(&mut self, entry: DirEntry) {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            return;
        }
        let reg = registry();
        let path = entry.path();
        let detected = reg.detect(path);
        match detected {
            Detect::Unknown => return self.note_unknown(path),
            Detect::Binary => return self.note_binary(path),
            _ => {}
        }
        if let Detect::Lang(id) = detected
            && !self.opts.only.is_empty()
            && !self.opts.only.contains(&id)
        {
            return;
        }

        self.buf.clear();
        let read = File::open(path).and_then(|mut f| {
            if let Some(max) = self.opts.max_filesize
                && f.metadata()?.len() > max
            {
                return Ok(false);
            }
            f.read_to_end(&mut self.buf).map(|_| true)
        });
        match read {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                self.local.errors.push(format!("{}: {e}", path.display()));
                return;
            }
        }

        let id = match detected {
            Detect::Lang(id) => id,
            _ => match reg.detect_shebang(&self.buf) {
                Some(id) if self.opts.only.is_empty() || self.opts.only.contains(&id) => id,
                Some(_) => return,
                None if has_nul(&self.buf) => return self.note_binary(path),
                None => return self.note_unknown(path),
            },
        };

        if has_nul(&self.buf) {
            return self.note_binary(path);
        }

        let idx = id as usize;
        let stats = counter::count(&self.buf, &LANGUAGES[idx], &reg.special[idx]);
        self.local.langs[idx].add(&stats);
        if self.opts.keep_files {
            self.local.files.push(FileStat {
                path: entry.into_path(),
                lang: id,
                stats,
            });
        }
    }
}

/// Binary sniff, same heuristic as git: a NUL byte in the first 8 KiB.
fn has_nul(buf: &[u8]) -> bool {
    memchr::memchr(0, &buf[..buf.len().min(8192)]).is_some()
}

/// `.png` for `logo.PNG`; the whole name for files without an extension.
fn kind(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot..].to_ascii_lowercase(),
        _ => name.into_owned(),
    }
}

/// A path given on the command line.
struct Root {
    path: PathBuf,
    canonical: PathBuf,
}

/// Decides which entries the walker visits.
struct Filter {
    /// The given paths, without duplicates.
    roots: Vec<Root>,
    /// Canonical paths of roots that lie inside another root. The outer walk
    /// skips them, so their files are only counted by their own walk.
    nested: Vec<PathBuf>,
    excludes: Override,
}

impl Filter {
    fn new(paths: &[PathBuf], excludes: Override) -> Self {
        let mut roots: Vec<Root> = Vec::new();
        for path in paths {
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            if roots.iter().all(|r| r.canonical != canonical) {
                roots.push(Root {
                    path: path.clone(),
                    canonical,
                });
            }
        }
        let nested = roots
            .iter()
            .map(|r| &r.canonical)
            .filter(|c| {
                roots
                    .iter()
                    .any(|o| o.canonical != **c && c.starts_with(&o.canonical))
            })
            .cloned()
            .collect();
        Filter {
            roots,
            nested,
            excludes,
        }
    }

    fn keep(&self, entry: &DirEntry) -> bool {
        // Never descend into VCS metadata, even with --hidden.
        if matches!(
            entry.file_name().to_str(),
            Some(".git" | ".hg" | ".svn" | ".jj")
        ) {
            return false;
        }
        // Paths given explicitly are always walked.
        if entry.depth() == 0 || (self.nested.is_empty() && self.excludes.is_empty()) {
            return true;
        }

        let path = entry.path();
        let Some(full) = self.canonical(path, entry.depth()) else {
            return true;
        };
        if self.nested.contains(&full) {
            return false;
        }
        // Globs match relative to any root containing the entry, or against
        // the path as it was given (`rcloc a b -e b/vendor`).
        let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
        let excluded = |p: &Path| self.excludes.matched(p, is_dir).is_ignore();
        !excluded(path)
            && !self
                .roots
                .iter()
                .filter_map(|r| full.strip_prefix(&r.canonical).ok())
                .any(excluded)
    }

    /// `path`, found `depth` levels below its root, with the root made canonical.
    fn canonical(&self, path: &Path, depth: usize) -> Option<PathBuf> {
        let root = path.ancestors().nth(depth)?;
        let root = self.roots.iter().find(|r| r.path == root)?;
        Some(root.canonical.join(path.strip_prefix(&root.path).ok()?))
    }
}

pub fn run(opts: &Options) -> Report {
    // Rooted at "." so globs are matched against exactly the paths we pass in.
    let mut excludes = OverrideBuilder::new(".");
    for g in &opts.excludes {
        if let Err(e) = excludes.add(&format!("!{g}")) {
            eprintln!("rcloc: bad exclude glob '{g}': {e}");
            std::process::exit(2);
        }
    }
    let filter = Filter::new(&opts.paths, excludes.build().expect("valid overrides"));

    let mut builder = WalkBuilder::new(&filter.roots[0].path);
    for r in &filter.roots[1..] {
        builder.add(&r.path);
    }
    builder
        .hidden(!opts.hidden)
        .follow_links(opts.follow)
        .require_git(false)
        .threads(opts.threads)
        .git_ignore(!opts.no_ignore)
        .git_global(!opts.no_ignore)
        .git_exclude(!opts.no_ignore)
        .ignore(!opts.no_ignore)
        .parents(!opts.no_ignore);
    builder.filter_entry(move |e| filter.keep(e));

    let shared = Arc::new(Mutex::new(Report::new()));
    builder.build_parallel().run(|| {
        let mut w = Worker {
            local: Report::new(),
            buf: Vec::with_capacity(64 * 1024),
            shared: Arc::clone(&shared),
            opts,
        };
        Box::new(move |res| {
            match res {
                Ok(entry) => w.visit(entry),
                Err(e) => w.local.errors.push(e.to_string()),
            }
            WalkState::Continue
        })
    });

    Arc::try_unwrap(shared)
        .ok()
        .expect("workers finished")
        .into_inner()
        .unwrap()
}
