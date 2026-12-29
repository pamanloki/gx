//! Everything that talks to the git binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Debug, PartialEq)]
pub struct File {
    pub index: char,
    pub work: char,
    pub path: String,
    /// old name of a rename or copy
    pub from: Option<String>,
}

impl File {
    pub fn untracked(&self) -> bool {
        self.index == '?'
    }
    pub fn conflicted(&self) -> bool {
        matches!((self.index, self.work), ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D'))
    }
    /// fully staged, nothing left in the work tree
    pub fn staged(&self) -> bool {
        !self.untracked() && !self.conflicted() && self.work == ' '
    }
    pub fn paths(&self) -> Vec<&str> {
        std::iter::once(self.path.as_str()).chain(self.from.as_deref()).collect()
    }
}

/// Output of `git status --porcelain=v1 -z`.
pub fn parse_status(text: &str) -> Vec<File> {
    let mut parts = text.split('\0');
    let mut files = Vec::new();
    while let Some(entry) = parts.next() {
        let mut chars = entry.chars();
        let (Some(index), Some(work), Some(' ')) = (chars.next(), chars.next(), chars.next()) else {
            continue;
        };
        let path = chars.as_str().to_string();
        let renamed = matches!(index, 'R' | 'C') || matches!(work, 'R' | 'C');
        let from = if renamed { parts.next().map(str::to_string) } else { None };
        files.push(File { index, work, path, from });
    }
    files
}

pub struct Repo {
    pub root: PathBuf,
}

impl Repo {
    pub fn open(dir: &Path) -> Option<Repo> {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .ok()?;
        let root = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        (out.status.success() && !root.is_empty()).then(|| Repo { root: root.into() })
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&self.root).arg("--literal-pathspecs").args(args);
        cmd
    }

    fn exec(&self, args: &[&str]) -> std::io::Result<Output> {
        // background refreshes must not fight over index.lock
        self.command(args).env("GIT_OPTIONAL_LOCKS", "0").output()
    }

    /// A command that must never ask anything on the terminal the TUI owns.
    pub fn quiet_command(&self, args: &[&str]) -> Command {
        let mut cmd = self.command(args);
        cmd.stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true");
        // keep a custom ssh command if there is one
        if std::env::var_os("GIT_SSH_COMMAND").is_none() && self.line(&["config", "core.sshCommand"]).is_empty() {
            cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        cmd
    }

    /// stdout on success, empty otherwise
    pub fn read(&self, args: &[&str]) -> String {
        match self.exec(args) {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
            _ => String::new(),
        }
    }

    pub fn line(&self, args: &[&str]) -> String {
        self.read(args).trim().to_string()
    }

    /// Run a change; the error carries git's own message.
    pub fn apply(&self, args: &[&str]) -> Result<(), String> {
        let out = self.command(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        let msg = String::from_utf8_lossy(&out.stderr);
        Err(msg.lines().find(|l| !l.trim().is_empty()).unwrap_or("git failed").to_string())
    }

    /// Like `apply`, for commands that would otherwise open an editor.
    pub fn apply_quiet(&self, args: &[&str]) -> Result<(), String> {
        let out = self.quiet_command(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        let msg = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let line = msg.lines().find(|l| l.starts_with("CONFLICT") || l.starts_with("error") || l.starts_with("fatal"));
        Err(line.or_else(|| msg.lines().find(|l| !l.trim().is_empty())).unwrap_or("git failed").to_string())
    }

    /// An unfinished "rebase" or "merge".
    pub fn unfinished(&self) -> Option<&'static str> {
        let exists = |name: &str| {
            let path = self.line(&["rev-parse", "--git-path", name]);
            !path.is_empty() && self.root.join(path).exists()
        };
        if exists("rebase-merge") || exists("rebase-apply") {
            Some("rebase")
        } else if exists("MERGE_HEAD") {
            Some("merge")
        } else {
            None
        }
    }

    fn with_paths(&self, args: &[&str], paths: &[&str]) -> Result<(), String> {
        let mut all = args.to_vec();
        all.push("--");
        all.extend(paths);
        self.apply(&all)
    }

    pub fn status(&self) -> Vec<File> {
        parse_status(&self.read(&["status", "--porcelain=v1", "-z", "-uall"]))
    }

    pub fn toggle(&self, f: &File) -> Result<(), String> {
        if f.staged() {
            self.with_paths(&["reset", "-q"], &f.paths())
        } else {
            self.with_paths(&["add", "-A"], &[&f.path])
        }
    }

    pub fn discard(&self, f: &File) -> Result<(), String> {
        if f.untracked() {
            self.with_paths(&["clean", "-fq"], &[&f.path])
        } else {
            self.with_paths(&["restore", "--source=HEAD", "--staged", "--worktree"], &f.paths())
        }
    }

    pub fn diff(&self, f: &File) -> String {
        if f.untracked() {
            let path = self.root.join(&f.path);
            if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() < 512 * 1024) {
                return "new file (too big or not a regular file)".into();
            }
            return match std::fs::read_to_string(path) {
                Ok(text) => text.lines().map(|l| format!("+{l}\n")).collect(),
                Err(_) => "new binary file".into(),
            };
        }
        let mut out = String::new();
        for (title, extra) in [("staged", Some("--cached")), ("not staged", None)] {
            let mut args = vec!["diff", "--no-ext-diff"];
            args.extend(extra);
            args.push("--");
            args.extend(f.paths());
            let text = self.read(&args);
            if !text.is_empty() {
                out.push_str(&format!("── {title} ──\n{text}"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status() {
        let f = parse_status("M  a b.rs\0 M c\0R  new\0old\0?? x\0");
        assert_eq!(f.len(), 4);
        assert!(f[0].staged() && !f[1].staged() && f[3].untracked());
        assert_eq!(f[0].path, "a b.rs");
        assert_eq!(f[2].from.as_deref(), Some("old"));
    }
}
