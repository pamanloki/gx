# gx

Small git TUI with account switching.

```sh
make && sudo make install
gx
```

`space` stage · `a` all · `c` commit (all, if nothing is staged) · `t` release · `C` amend · `u` undo commit · `e` edit · `s`/`S` stash/pop · `f` fetch · `L` last log · `p` push · `P` pull · `A` account · `d` discard · `1 2 3` Files/Log/Branches · `?` help · `q` quit

The commit box suggests a `type(scope): summary` message with details in the body: `enter` uses it, typing replaces it, `tab` edits it.

Accounts: `~/.config/gx/accounts` (created on first run), one per line: `name ssh-host email`. Use `-` as email for your global git identity.

Run `gx` in a plain folder to create a repository, pick an account and set the remote.
