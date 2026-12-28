//! A commit message guessed from the files about to be committed.

use std::{cmp::Reverse, collections::HashMap};

use crate::git::{File, Repo};
use crate::release;

fn verb(f: &File) -> &'static str {
    match (f.index, f.work) {
        ('?', _) | ('A', _) => "add",
        ('D', _) | (_, 'D') => "remove",
        ('R', _) => "rename",
        _ => "update",
    }
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `key=value` from a void-packages template.
fn field<'a>(template: &'a str, key: &str) -> Option<&'a str> {
    template
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .map(|v| v.trim().trim_matches('"'))
}

/// Void Linux style, when everything belongs to one srcpkgs/<name>/.
fn package(repo: &Repo, files: &[&File]) -> Option<String> {
    let name = files.first()?.path.strip_prefix("srcpkgs/")?.split('/').next()?;
    let dir = format!("srcpkgs/{name}/");
    if !files.iter().all(|f| f.path.starts_with(&dir)) {
        return None;
    }
    let template = format!("{dir}template");
    let new = std::fs::read_to_string(repo.root.join(&template)).ok();
    let Some(new) = new else {
        return Some(format!("{name}: remove package"));
    };
    let old = repo.read(&["show", &format!("HEAD:{template}")]);
    let version = field(&new, "version")?;
    let revision = field(&new, "revision").unwrap_or("1");
    Some(if old.is_empty() {
        format!("New package: {name}-{version}_{revision}")
    } else if field(&old, "version") != Some(version) {
        format!("{name}: update to {version}")
    } else if field(&old, "revision").unwrap_or("1") != revision {
        format!("{name}: revbump to {revision}")
    } else {
        format!("{name}: update template")
    })
}

/// Files that only follow along with a change.
fn noise(path: &str) -> bool {
    matches!(base(path), "Cargo.lock" | "Cargo.toml" | "README.md" | "LICENSE" | ".gitignore")
}

/// "src/app.rs" -> "app"
fn stem(path: &str) -> &str {
    let name = base(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !noise(path) => stem,
        _ => name,
    }
}

/// "add suggest, update app, view". `files` come biggest change first.
pub fn plain(files: &[&File]) -> String {
    let mut main: Vec<&File> = files.iter().filter(|f| !noise(&f.path)).copied().collect();
    if main.is_empty() {
        main = files.iter().filter(|f| base(&f.path) != "Cargo.lock").copied().collect();
    }
    if main.is_empty() {
        main = files.to_vec();
    }
    if let [one] = main[..] {
        return match &one.from {
            Some(from) if verb(one) == "rename" => format!("rename {} to {}", base(from), base(&one.path)),
            _ => format!("{} {}", verb(one), base(&one.path)),
        };
    }
    let mut parts = Vec::new();
    for kind in ["add", "remove", "rename", "update"] {
        let names: Vec<&str> = main.iter().filter(|f| verb(f) == kind).map(|f| stem(&f.path)).collect();
        if names.is_empty() {
            continue;
        }
        let mut part = format!("{kind} {}", names[..names.len().min(3)].join(", "));
        if names.len() > 3 {
            part += &format!(" +{}", names.len() - 3);
        }
        parts.push(part);
    }
    parts.join(", ")
}

/// Name of the function a line defines: Rust, Python, Go, JS or shell.
fn definition(line: &str) -> Option<&str> {
    let mut rest = line.trim_start();
    for prefix in ["export ", "pub(crate) ", "pub ", "const ", "async ", "unsafe "] {
        rest = rest.strip_prefix(prefix).unwrap_or(rest);
    }
    let ident = |c: char| !c.is_alphanumeric() && c != '_';
    let keyword = ["fn ", "def ", "function ", "func "].iter().find_map(|k| rest.strip_prefix(k));
    let name = match keyword {
        Some(after) => after.split(ident).next()?,
        None => rest.split_once("() {")?.0,
    };
    (!name.is_empty() && !name.contains(ident)).then_some(name)
}

/// "suggest: add noise, stem" from the functions a diff adds or removes.
fn functions(path: &str, diff: &str) -> Option<String> {
    let names = |sign: char| -> Vec<&str> {
        diff.lines().filter_map(|l| definition(l.strip_prefix(sign)?)).collect()
    };
    let (added, removed) = (names('+'), names('-'));
    let only = |a: &[&str], b: &[&str]| -> Vec<String> {
        a.iter().filter(|n| !b.contains(n)).map(|n| n.to_string()).collect()
    };
    let mut parts = Vec::new();
    for (kind, list) in [("add", only(&added, &removed)), ("remove", only(&removed, &added))] {
        if !list.is_empty() {
            let more = if list.len() > 2 { format!(" +{}", list.len() - 2) } else { String::new() };
            parts.push(format!("{kind} {}{more}", list[..list.len().min(2)].join(", ")));
        }
    }
    (!parts.is_empty()).then(|| format!("{}: {}", stem(path), parts.join(", ")))
}

/// plain(), or function names when only one file really changed.
fn describe(repo: &Repo, files: &[&File]) -> String {
    let code: Vec<&&File> = files.iter().filter(|f| !noise(&f.path)).collect();
    if let [one] = code[..]
        && verb(one) == "update"
        && let Some(message) = functions(&one.path, &repo.read(&["diff", "HEAD", "--", &one.path]))
    {
        return message;
    }
    plain(files)
}

/// The new crate version, when this commit changes it.
fn bumped(repo: &Repo, files: &[&File]) -> Option<String> {
    files.iter().find(|f| f.path == "Cargo.toml")?;
    let new = std::fs::read_to_string(repo.root.join("Cargo.toml")).ok()?;
    let (_, new) = release::package(&new)?;
    let (_, old) = release::package(&repo.read(&["show", "HEAD:Cargo.toml"]))?;
    (old != new).then_some(new)
}

/// Biggest change first; new files have no diff yet and stay in front.
fn by_size(repo: &Repo, files: &mut [&File]) {
    let numstat = repo.read(&["diff", "HEAD", "--numstat", "--no-renames", "-z"]);
    let sizes: HashMap<&str, u64> = numstat
        .split('\0')
        .filter_map(|record| {
            let mut cols = record.splitn(3, '\t');
            let added: u64 = cols.next()?.parse().ok()?;
            let removed: u64 = cols.next()?.parse().ok()?;
            Some((cols.next()?, added + removed))
        })
        .collect();
    files.sort_by_key(|f| Reverse(sizes.get(f.path.as_str()).copied().unwrap_or(u64::MAX)));
}

/// Staged files are what gets committed, or all of them when none is staged.
pub fn message(repo: &Repo, files: &[File], first_commit: bool) -> String {
    if first_commit {
        return "initial commit".into();
    }
    let staged: Vec<&File> = files.iter().filter(|f| !f.untracked() && f.index != ' ').collect();
    let mut chosen = if staged.is_empty() { files.iter().collect() } else { staged };
    if let Some(message) = package(repo, &chosen) {
        return message;
    }
    by_size(repo, &mut chosen);
    match bumped(repo, &chosen) {
        Some(v) if chosen.iter().all(|f| noise(&f.path)) => format!("v{v}"),
        Some(v) => {
            // the version already leads, so drop the "file: " prefix
            let what = describe(repo, &chosen);
            format!("v{v}: {}", what.split_once(": ").map_or(what.as_str(), |(_, rest)| rest))
        }
        None => describe(repo, &chosen),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(index: char, path: &str) -> File {
        File { index, work: ' ', path: path.into(), from: None }
    }

    #[test]
    fn messages() {
        let (a, b) = (file('M', "src/a.rs"), file('M', "src/b.rs"));
        let (c, d) = (file('A', "src/c.rs"), file('M', "src/d.rs"));
        let lock = file('M', "Cargo.lock");
        assert_eq!(plain(&[&a]), "update a.rs");
        assert_eq!(plain(&[&a, &lock]), "update a.rs");
        assert_eq!(plain(&[&c]), "add c.rs");
        assert_eq!(plain(&[&a, &c, &b]), "add c, update a, b");
        assert_eq!(plain(&[&a, &b, &d, &file('M', "src/e.rs")]), "update a, b, d +1");
        let diff = "+++ b/x.rs\n+pub fn noise(p: &str) {\n-    fn old() {\n+    let x = 1;\n";
        assert_eq!(functions("src/x.rs", diff).as_deref(), Some("x: add noise, remove old"));
        assert_eq!(functions("x.sh", "+setup() {\n").as_deref(), Some("x: add setup"));
        assert_eq!(functions("x.rs", "+    let y = f();\n"), None);
        assert_eq!(field("version=1.2\nrevision=3\n", "revision"), Some("3"));
    }
}
