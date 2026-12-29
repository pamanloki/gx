# gx

Small git TUI with account switching.

```sh
make && sudo make install
gx
```

The line above the keys always says what to do next.

`c` commit (all, if nothing is staged) · `Q` commit and push · `p` push · `P` pull · `t` release · `T` publish or rebuild the last tag's release · `space` stage · `a` all · `i` ignore · `e` edit · `d` discard · `C` amend · `u` undo commit · `s`/`S` stash/pop · `f` fetch · `o` open on GitHub · `L` last log · `A` account · `1 2 3` Files/Log/Branches · `?` help · `q` quit

During a rebase or merge, `enter` continues and `X` aborts. Files that look like secrets, or are over 5 MB, are confirmed before committing.

A repository owned by one of your accounts switches to it on open. `gx clone [owner/]repo` clones with the right account.

Releases, workflow status and creating a missing repository need [`gh`](https://cli.github.com), logged in as each account (`gh auth login`).

The commit box suggests a `type(scope): summary` message with details in the body: `enter` uses it, typing replaces it, `tab` edits it.

Accounts: `~/.config/gx/accounts` (created on first run), one per line: `name ssh-host email`. Use `-` as email for your global git identity.

Run `gx` in a plain folder to create a repository, pick an account and set the remote.

## Keys shared by vx, gx, tx and sxu

| key | does |
| --- | --- |
| `j` `k` / arrows | move |
| `tab`, `1` `2` `3` | change view |
| `/` | search |
| `enter` | main action |
| `r` | refresh |
| `?` | all keys |
| `esc` | back / clear |
| `q` | quit |
