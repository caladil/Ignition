# Ignition

> **This is a personal library, published as-is.**
>
> Ignition exists to serve my own projects, which depend on it as a public git
> dependency. You're welcome to read it, fork it, or copy from it under the MIT
> licence — but please don't expect support, releases on any schedule, or a
> stable API. It changes when my projects need it to change, and version numbers
> track that, not anyone else's upgrade path.
>
> This repository is a generated snapshot of a private development repo. Issues
> and pull requests opened here aren't monitored, and anything committed to it
> is overwritten by the next publish. If you want to build on it, fork it.

An opinionated Rust library for the foundational plumbing every desktop and CLI
application re-needs: **layered configuration**, **structured logging**,
**self-update**, and a **standard CLI surface**.

The design principle across all four: **you own the *what* — your config schema,
your switches, your binary list. Ignition owns the *how* — loading, layering,
platform paths, rotation, graceful degradation, install mechanics.**

## What it does

**`ignition::config`** — load a strongly-typed config generic over *your* `serde`
schema, from the platform-correct location. Four layers deep-merged per field:
defaults ← user file ← environment ← a compile-time locked fragment for values
the user must not be able to override. A broken or malformed config degrades to
defaults; it never crashes your app. A `Reloadable<C>` handle lets long-lived
processes pick up config changes — including a live log level — without
restarting.

**`ignition::logging`** — `tracing`-based logging with a global on/off switch and
a log directory next to the config file. Retention is count-based by default
(current plus the previous *N* logs), or size-based with rolling and pruning at
a configurable threshold for daemons. The live log level can be swapped on a
running process. Near-zero cost when disabled, and every failure mode except a
double-`init` degrades to a no-op logger with a warning on stderr rather than an
error you have to handle.

**`ignition::update`** — config-driven self-update. Reinstall your binaries from
a local checkout (`cargo install --path`) or from the latest tag of a remote git
repository, with Windows self-replacement handled. You supply the binary list.

**`ignition::cli`** — a `clap`-based standard CLI surface (`help`, `version`,
`update`) where each command is spelled as a verb, a flag, both, or switched off
entirely, composing alongside your own arguments.

## Install

Ignition is consumed as a git dependency, pinned to a tag:

```toml
[dependencies]
ignition = { git = "https://github.com/caladil/Ignition", tag = "v0.3.0" }
```

## Quick start

```rust
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default)]
struct MyConfig {
    theme: String,
    #[serde(default)]
    logging: ignition::logging::LogConfig,
}

let cfg: MyConfig = ignition::config::load("myapp");
let _guard = ignition::logging::init("myapp", &cfg.logging);
tracing::info!("started");
```

That is the whole integration: your schema, your app name. Ignition resolves the
platform config path, merges the layers, and puts the log file where it belongs.

## Conventions

Ignition forbids `unsafe` outright, and warns on `unwrap`, `expect` and `panic`
in its own source. Cargo features are additive — anything a library enables is
forced on every consumer downstream — so dependencies are pulled in with
`default-features = false` and an explicit feature list. Colored and wrapped
help output, for instance, is left as your opt-in rather than imposed here.

Version `0.3.0` is a breaking release: it replaces `figment` with an in-house
config merge and drops several dependencies.

## License

MIT — see `LICENSE.txt`.

## Authorship

Primarily authored by Claude (Anthropic).
