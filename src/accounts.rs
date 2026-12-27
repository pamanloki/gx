//! Accounts live in ~/.config/gx/accounts, one per line: name host email
//! An email of "-" means: use your global git identity.

use std::{env, fs, path::PathBuf};

use crate::git::Repo;

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub host: String,
    pub email: Option<String>,
}

const DEFAULT: &str = "\
# name       ssh-host           email (- = global git identity)
solocco      github.com         -
pamanloki    github-pamanloki   pamanloki@gmail.com
";

pub fn path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("gx/accounts")
}

pub fn parse(text: &str) -> Vec<Account> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (name, host) = (f.next()?, f.next()?);
            let email = f.next().filter(|e| *e != "-").map(str::to_string);
            Some(Account { name: name.into(), host: host.into(), email })
        })
        .collect()
}

/// Reads the file, creating it on first run.
pub fn load() -> Vec<Account> {
    let file = path();
    if !file.exists()
        && let Some(dir) = file.parent()
    {
        let _ = fs::create_dir_all(dir);
        let _ = fs::write(&file, DEFAULT);
    }
    parse(&fs::read_to_string(file).unwrap_or_else(|_| DEFAULT.into()))
}

/// Host and "owner/repo" of a remote URL.
pub fn split_url(url: &str) -> Option<(&str, &str)> {
    if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        return Some((host, path));
    }
    let (left, path) = url.split_once(':')?;
    if left.contains('/') {
        return None;
    }
    Some((left.rsplit('@').next()?, path))
}

pub fn switch(repo: &Repo, account: &Account) -> Result<(), String> {
    // the stored URL, not one rewritten by insteadOf
    let url = repo.line(&["config", "--get", "remote.origin.url"]);
    if !url.is_empty() {
        let (_, path) = split_url(&url).ok_or("origin is not a network remote")?;
        let new = format!("git@{}:{path}", account.host);
        repo.apply(&["remote", "set-url", "origin", &new])?;
    }
    match &account.email {
        Some(email) => {
            repo.apply(&["config", "user.name", &account.name])?;
            repo.apply(&["config", "user.email", email])?;
        }
        None => {
            // failing only means the key was not set
            let _ = repo.apply(&["config", "--unset", "user.name"]);
            let _ = repo.apply(&["config", "--unset", "user.email"]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(split_url("git@github.com:a/b.git"), Some(("github.com", "a/b.git")));
        assert_eq!(split_url("https://github.com/a/b"), Some(("github.com", "a/b")));
        assert_eq!(split_url("ssh://git@host/a/b"), Some(("host", "a/b")));
        assert_eq!(split_url("/srv/repo"), None);
    }

    #[test]
    fn default_file() {
        let a = parse(DEFAULT);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].email, None);
        assert_eq!(a[1].host, "github-pamanloki");
    }
}
