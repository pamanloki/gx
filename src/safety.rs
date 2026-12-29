//! Spotting files that probably should not be committed.

use std::{fs, path::Path};

const LIMIT: u64 = 5 * 1024 * 1024;

fn secret_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let env = name == ".env" || (name.starts_with(".env.") && !name.ends_with(".example") && !name.ends_with(".sample"));
    env || matches!(name, "id_rsa" | "id_ed25519" | "credentials.json") || name.ends_with(".pem") || name.ends_with(".key")
}

fn private_key(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("-----BEGIN ") && l.ends_with("PRIVATE KEY-----"))
}

/// "path: why" for every suspicious file.
pub fn check<'a>(root: &Path, paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    paths
        .filter_map(|path| {
            let file = root.join(path);
            let meta = file.symlink_metadata().ok().filter(|m| m.is_file())?;
            let why = if secret_name(path) {
                "looks like a secret"
            } else if meta.len() > LIMIT {
                "bigger than 5 MB"
            } else if fs::read_to_string(&file).is_ok_and(|t| private_key(&t)) {
                "contains a private key"
            } else {
                return None;
            };
            Some(format!("{path}: {why}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(secret_name("a/.env") && secret_name(".env.local") && secret_name("x.pem"));
        assert!(!secret_name(".env.example") && !secret_name("src/env.rs"));
        assert!(private_key("-----BEGIN OPENSSH PRIVATE KEY-----\n"));
        assert!(!private_key("let x = \"-----BEGIN PRIVATE KEY-----\";"));
    }
}
