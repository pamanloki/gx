//! Picking the next version and writing it into Cargo.toml and Cargo.lock.

use std::{fs, path::Path};

/// "1.2.3" -> "1.2.4"
pub fn bump(version: &str) -> Option<String> {
    let (head, patch) = version.rsplit_once('.')?;
    Some(format!("{head}.{}", patch.parse::<u64>().ok()? + 1))
}

/// (name, version) from the [package] section.
pub fn package(manifest: &str) -> Option<(String, String)> {
    let mut lines = manifest.lines().skip_while(|l| l.trim() != "[package]").skip(1);
    let (mut name, mut version) = (None, None);
    for line in lines.by_ref().take_while(|l| !l.starts_with('[')) {
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"').to_string();
            match key.trim() {
                "name" => name = Some(value),
                "version" => version = Some(value),
                _ => {}
            }
        }
    }
    Some((name?, version?))
}

/// What to offer when tagging: the unreleased crate version, else the next one.
pub fn suggest(root: &Path, tags: &[&str]) -> String {
    let latest = tags.first().copied();
    let current = fs::read_to_string(root.join("Cargo.toml")).ok().and_then(|m| package(&m));
    match current {
        Some((_, v)) if !tags.contains(&v.as_str()) => v,
        _ => latest.and_then(bump).unwrap_or_else(|| "0.1.0".into()),
    }
}

/// Set the crate version. Returns the files that changed.
pub fn set_version(root: &Path, new: &str) -> Result<Vec<&'static str>, String> {
    let Ok(manifest) = fs::read_to_string(root.join("Cargo.toml")) else {
        return Ok(Vec::new());
    };
    let Some((name, old)) = package(&manifest) else {
        return Ok(Vec::new());
    };
    if old == new {
        return Ok(Vec::new());
    }
    let write = |file: &str, text: String| fs::write(root.join(file), text).map_err(|e| format!("{file}: {e}"));
    let line = format!("\nversion = \"{old}\"");
    write("Cargo.toml", manifest.replacen(&line, &format!("\nversion = \"{new}\""), 1))?;
    let mut changed = vec!["Cargo.toml"];
    if let Ok(lock) = fs::read_to_string(root.join("Cargo.lock")) {
        let entry = |v: &str| format!("name = \"{name}\"\nversion = \"{v}\"");
        if lock.contains(&entry(&old)) {
            write("Cargo.lock", lock.replacen(&entry(&old), &entry(new), 1))?;
            changed.push("Cargo.lock");
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(bump("0.5.9").as_deref(), Some("0.5.10"));
        let m = "[package]\nname = \"gx\"\nversion = \"0.6.0\"\n[dependencies]\nversion = \"9\"\n";
        assert_eq!(package(m), Some(("gx".into(), "0.6.0".into())));
    }
}
