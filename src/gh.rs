//! The `gh` CLI: releases, new repositories, workflow status.

use std::path::Path;
use std::process::{Command, Stdio};

/// A `gh` command acting as the given account, which never prompts.
pub fn command(user: &str, args: &[&str]) -> Result<Command, String> {
    let out = Command::new("gh")
        .args(["auth", "token", "--user", user])
        .output()
        .map_err(|_| "gh is missing: xbps-install github-cli".to_string())?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || token.is_empty() {
        return Err(format!("gh is not logged in as {user}: run gh auth login"));
    }
    let mut cmd = Command::new("gh");
    cmd.args(args).env("GH_TOKEN", token).env("GH_PROMPT_DISABLED", "1").stdin(Stdio::null());
    Ok(cmd)
}

fn workflows(root: &Path) -> impl Iterator<Item = String> {
    std::fs::read_dir(root.join(".github/workflows"))
        .into_iter()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok())
}

pub fn has_workflows(root: &Path) -> bool {
    workflows(root).next().is_some()
}

/// Whether pushing a tag makes GitHub publish the release by itself.
pub fn releases_on_tag(root: &Path) -> bool {
    workflows(root).any(|w| is_release_workflow(&w))
}

fn is_release_workflow(text: &str) -> bool {
    text.contains("tags:") && (text.contains("gh release create") || text.contains("action-gh-release"))
}

/// "status conclusion ref" of the newest run, as text for the header.
pub fn describe_run(line: &str) -> Option<(String, bool)> {
    let mut f = line.trim_end().split('\t');
    let (status, conclusion, name) = (f.next()?, f.next()?, f.next()?);
    if status.is_empty() {
        return None;
    }
    Some(match (status, conclusion) {
        ("completed", "success") => (format!("✓ {name}"), false),
        ("completed", c) => (format!("✗ {name} {c}"), false),
        _ => (format!("● {name} building"), true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs() {
        assert_eq!(describe_run("completed\tsuccess\t1.0.0\n"), Some(("✓ 1.0.0".into(), false)));
        assert_eq!(describe_run("in_progress\t\tmain"), Some(("● main building".into(), true)));
        assert_eq!(describe_run(""), None);
        assert!(is_release_workflow("on:\n push:\n  tags: [x]\nrun: gh release create"));
        assert!(!is_release_workflow("on: [push]"));
    }
}
