//! End-to-end tests that run the built binary against small directory trees.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// A fresh directory tree holding a one-line JS file at each of `files`.
fn tree(name: &str, files: &[&str]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    for f in files {
        let path = root.join(f);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "let a = 1;\n").unwrap();
    }
    root
}

/// Run in `dir` and return the counted paths, sorted, relative to `dir`.
fn counted(dir: &Path, args: &[&str]) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_rcloc"))
        .current_dir(dir)
        .args(args)
        .args(["--files", "-o", "csv"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let prefix = format!("{}/", dir.display());
    let mut paths: Vec<_> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .skip(1)
        .map(|l| l.split(',').nth(1).unwrap())
        .map(|p| p.strip_prefix(&prefix).unwrap_or(p))
        .map(|p| p.strip_prefix("./").unwrap_or(p).to_owned())
        .collect();
    paths.sort();
    paths
}

#[test]
fn overlapping_paths_count_once() {
    let dir = tree("overlap", &["src/a.js", "src/sub/b.js", "other/c.js"]);
    let src = ["src/a.js", "src/sub/b.js"];
    assert_eq!(counted(&dir, &["src", "src/a.js"]), src);
    assert_eq!(counted(&dir, &["src/a.js", "src"]), src);
    assert_eq!(counted(&dir, &["src", "src/sub"]), src);
    assert_eq!(counted(&dir, &["src", "./src/", "other/../src"]), src);
    let abs = dir.join("src");
    assert_eq!(counted(&dir, &["src/sub", abs.to_str().unwrap()]), src);
    let all = ["other/c.js", "src/a.js", "src/sub/b.js"];
    assert_eq!(counted(&dir, &[".", "src", "src/sub/b.js"]), all);
}

#[test]
fn explicit_path_overrides_ignore_file() {
    let dir = tree("explicit", &["a.js", "gen/b.js", "gen/c.js"]);
    fs::write(dir.join(".ignore"), "gen/\n").unwrap();
    assert_eq!(counted(&dir, &["."]), ["a.js"]);
    assert_eq!(counted(&dir, &[".", "gen/b.js"]), ["a.js", "gen/b.js"]);
}

#[test]
fn excludes_apply_to_every_path() {
    let files = ["a/m.js", "a/vendor/x.js", "b/m.js", "b/vendor/x.js"];
    let dir = tree("excludes", &files);
    let own = ["a/m.js", "b/m.js"];
    for glob in ["vendor", "vendor/**", "/vendor", "vendor/*.js"] {
        assert_eq!(counted(&dir, &["a", "b", "-e", glob]), own, "{glob}");
        let (a, b) = (dir.join("a"), dir.join("b"));
        let abs = [a.to_str().unwrap(), b.to_str().unwrap(), "-e", glob];
        assert_eq!(counted(&dir, &abs), own, "{glob} (absolute paths)");
    }
    // Globs may also be written the way the path was given.
    let without_b = ["a/m.js", "a/vendor/x.js", "b/m.js"];
    assert_eq!(counted(&dir, &["a", "b", "-e", "b/vendor"]), without_b);
    // A path inside another one still honours globs relative to the outer one.
    let (outer, inner) = (dir.clone(), dir.join("b"));
    let nested = [outer.to_str().unwrap(), inner.to_str().unwrap()];
    assert_eq!(
        counted(&dir, &[nested[0], nested[1], "-e", "b/vendor"]),
        without_b
    );
}

#[test]
fn closed_pipe_is_not_an_error() {
    let dir = tree("pipe", &["a.js"]);
    for args in [&["--languages"][..], &["--skipped"], &[]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(env!("CARGO_BIN_EXE_rcloc"))
            .current_dir(&dir)
            .args(args)
            .stdout(writer)
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
    }
}
