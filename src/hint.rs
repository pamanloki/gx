//! Turns git's failure output into the next key to press.

/// First match wins, so the more specific messages come first.
const HINTS: [(&str, &str); 9] = [
    ("autostash resulted in conflicts", "Your uncommitted edits clash with the new commits. Fix the files (e). A copy stays in the stash."),
    ("untracked working tree files would be overwritten", "New files are in the way: s to stash, P to pull, then S."),
    ("would be overwritten", "Local changes are in the way: s to stash, P to pull, then S."),
    ("CONFLICT", "Fix the files (e), mark them fixed (space), then enter continues. X aborts."),
    ("[rejected]", "The remote has new commits: P to pull, then p to push."),
    ("no tracking information", "This branch was never pushed: press p first."),
    ("Repository not found", "No such repository for this account. Check the name and the account (A)."),
    ("Permission denied", "SSH key refused: check the account with A."),
    ("already a rebase", "A rebase is unfinished: enter continues, X aborts."),
];

pub fn for_output(text: &str) -> Option<&'static str> {
    HINTS.iter().find(|(needle, _)| text.contains(needle)).map(|h| h.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints() {
        let untracked = "error: The following untracked working tree files would be overwritten by checkout:";
        assert!(for_output(untracked).unwrap().starts_with("New files"));
        assert!(for_output("! [rejected] main -> main").unwrap().contains("P to pull"));
        assert_eq!(for_output("Already up to date."), None);
    }
}
