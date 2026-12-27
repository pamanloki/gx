//! A commit message guessed from the files about to be committed.

use crate::git::{File, Repo};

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

/// "add a, b" / "update 7 files in src"
pub fn plain(files: &[&File]) -> String {
    let Some(first) = files.first() else {
        return String::new();
    };
    let same = files.iter().all(|f| verb(f) == verb(first));
    let verb = if same { verb(first) } else { "update" };
    if let ("rename", [one], Some(from)) = (verb, files, &first.from) {
        return format!("rename {} to {}", base(from), base(&one.path));
    }
    if files.len() <= 3 {
        let names: Vec<&str> = files.iter().map(|f| base(&f.path)).collect();
        return format!("{verb} {}", names.join(", "));
    }
    let dir = first.path.split_once('/').map(|(d, _)| format!("{d}/"));
    match dir {
        Some(d) if files.iter().all(|f| f.path.starts_with(&d)) => {
            format!("{verb} {} files in {}", files.len(), d.trim_end_matches('/'))
        }
        _ => format!("{verb} {} files", files.len()),
    }
}

/// Staged files are what gets committed, or all of them when none is staged.
pub fn message(repo: &Repo, files: &[File], first_commit: bool) -> String {
    if first_commit {
        return "initial commit".into();
    }
    let staged: Vec<&File> = files.iter().filter(|f| !f.untracked() && f.index != ' ').collect();
    let chosen = if staged.is_empty() { files.iter().collect() } else { staged };
    package(repo, &chosen).unwrap_or_else(|| plain(&chosen))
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
        assert_eq!(plain(&[&a]), "update a.rs");
        assert_eq!(plain(&[&c, &a]), "update c.rs, a.rs");
        assert_eq!(plain(&[&c]), "add c.rs");
        assert_eq!(plain(&[&a, &b, &c, &d]), "update 4 files in src");
        assert_eq!(field("version=1.2\nrevision=3\n", "revision"), Some("3"));
    }
}
