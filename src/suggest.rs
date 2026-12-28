//! A commit message guessed from the files about to be committed, in the
//! `type(scope): summary` style with the details in the body.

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

/// Functions a diff (added, removed).
fn functions(diff: &str) -> (Vec<&str>, Vec<&str>) {
    let names = |sign: char| -> Vec<&str> {
        diff.lines().filter_map(|l| definition(l.strip_prefix(sign)?)).collect()
    };
    let (added, removed) = (names('+'), names('-'));
    // a changed signature shows up on both sides
    (only(&added, &removed), only(&removed, &added))
}

fn only<'a>(a: &[&'a str], b: &[&str]) -> Vec<&'a str> {
    a.iter().filter(|n| !b.contains(n)).copied().collect()
}

struct Change<'a> {
    file: &'a File,
    added: Vec<String>,
    removed: Vec<String>,
}

/// "add a, b" or "add a and 3 more"
fn short(verb: &str, names: &[String]) -> String {
    match names {
        [a] => format!("{verb} {a}"),
        [a, b] => format!("{verb} {a} and {b}"),
        _ => format!("{verb} {} and {} more", names[0], names.len() - 1),
    }
}

/// "- suggest: add definition(), functions()"
fn detail(c: &Change) -> String {
    if verb(c.file) != "update" {
        return format!("- {} {}", verb(c.file), c.file.path);
    }
    let mut parts = Vec::new();
    for (verb, names) in [("add", &c.added), ("remove", &c.removed)] {
        if !names.is_empty() {
            let calls: Vec<String> = names.iter().take(4).map(|n| format!("{n}()")).collect();
            let more = if names.len() > 4 { ", ..." } else { "" };
            parts.push(format!("{verb} {}{more}", calls.join(", ")));
        }
    }
    let what = if parts.is_empty() { "update".into() } else { parts.join(", ") };
    format!("- {}: {what}", stem(&c.file.path))
}

/// Conventional commit type. A fix cannot be told apart from other edits.
fn kind(changes: &[Change]) -> &'static str {
    let all = |test: fn(&str) -> bool| changes.iter().all(|c| test(&c.file.path));
    if all(|p| p.ends_with(".md")) {
        "docs"
    } else if all(|p| p.starts_with(".github/")) {
        "ci"
    } else if all(|p| p.starts_with("tests/")) {
        "test"
    } else if all(noise) {
        "chore"
    } else if changes.iter().any(|c| verb(c.file) == "add" || !c.added.is_empty()) {
        "feat"
    } else if changes.iter().any(|c| verb(c.file) != "update" || !c.removed.is_empty()) {
        "refactor"
    } else {
        "chore"
    }
}

/// (subject, body)
fn compose(changes: &[Change], files: &[&File], version: Option<&str>) -> (String, String) {
    if let Some(v) = version
        && files.iter().all(|f| noise(&f.path))
    {
        return (format!("chore(release): {v}"), String::new());
    }
    let kind = kind(changes);
    let mut body: Vec<String> = Vec::new();
    let mut detailed = changes.len() > 1;
    let subject = match changes {
        [one] if verb(one.file) == "update" && !(one.added.is_empty() && one.removed.is_empty()) => {
            detailed = true;
            let what = if one.added.is_empty() {
                short("remove", &one.removed)
            } else {
                short("add", &one.added)
            };
            format!("{kind}({}): {what}", stem(&one.file.path))
        }
        _ => format!("{kind}: {}", plain(files)),
    };
    if detailed {
        body.extend(changes.iter().take(8).map(detail));
        if changes.len() > 8 {
            body.push(format!("- and {} more files", changes.len() - 8));
        }
    }
    if let Some(v) = version {
        body.push(format!("- bump version to {v}"));
    }
    (subject, body.join("\n"))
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

/// (subject, body). Staged files are what gets committed, or all of them
/// when none is staged.
pub fn message(repo: &Repo, files: &[File], first_commit: bool) -> (String, String) {
    if first_commit {
        return ("initial commit".into(), String::new());
    }
    let staged: Vec<&File> = files.iter().filter(|f| !f.untracked() && f.index != ' ').collect();
    let mut chosen = if staged.is_empty() { files.iter().collect() } else { staged };
    // void-packages has its own style
    if let Some(subject) = package(repo, &chosen) {
        return (subject, String::new());
    }
    by_size(repo, &mut chosen);
    let mut code: Vec<&File> = chosen.iter().filter(|f| !noise(&f.path)).copied().collect();
    if code.is_empty() {
        code.clone_from(&chosen);
    }
    let changes: Vec<Change> = code
        .into_iter()
        .map(|file| {
            let diff = repo.read(&["diff", "HEAD", "--", &file.path]);
            let (added, removed) = functions(&diff);
            let own = |v: Vec<&str>| v.into_iter().map(String::from).collect();
            Change { file, added: own(added), removed: own(removed) }
        })
        .collect();
    compose(&changes, &chosen, bumped(repo, &chosen).as_deref())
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
        assert_eq!(functions(diff), (vec!["noise"], vec!["old"]));
        assert_eq!(functions("+setup() {\n").0, ["setup"]);

        let change = |file, added: &[&str]| Change {
            file,
            added: added.iter().map(|s| s.to_string()).collect(),
            removed: Vec::new(),
        };
        let one = [change(&a, &["x", "y", "z"])];
        let (subject, body) = compose(&one, &[&a, &lock], Some("1.0.1"));
        assert_eq!(subject, "feat(a): add x and 2 more");
        assert_eq!(body, "- a: add x(), y(), z()\n- bump version to 1.0.1");
        assert_eq!(compose(&[change(&b, &[])], &[&b], None), ("chore: update b.rs".into(), String::new()));
        assert_eq!(compose(&[change(&lock, &[])], &[&lock], Some("2.0.0")).0, "chore(release): 2.0.0");
        assert_eq!(field("version=1.2\nrevision=3\n", "revision"), Some("3"));
    }
}
