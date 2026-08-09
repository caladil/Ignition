# Athena

A design-decision and ticket tracker for human and AI software work.

## License

MIT — see `LICENSE`.

## Authorship

Primarily authored by Claude (Anthropic).

## Build

```
cargo install --path cmd/athena
```

## Authenticate

Athena talks to GitHub natively. Sign in once per machine with the GitHub
device flow — no `git`/`gh` login required:

```
athena auth
```

`athena auth --status` reports whether this machine is signed in; `athena auth
--logout` clears the stored token.
