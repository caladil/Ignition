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
**self-update**, a **standard CLI surface**, and the **agent-facing output** a
command line built for AI agents prints.

The design principle across all of them: **you own the *what* — your config
schema, your switches, your binary list, your verbs. Ignition owns the *how* —
loading, layering, platform paths, rotation, graceful degradation, install
mechanics, the shape of what a CLI prints.**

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

**`ignition::axi`** (feature `axi`) — what a command line built for agents
prints, after the ten AXI principles (Kun Chen, *AXI: Agent eXperience
Interface*): failures on stderr as `error[<kind>]: <message>` with numbered
`help[n]:` next steps, one exit-code table (0 ok, 1 runtime, 2 usage, 3 not
found, 4 auth, 5 unreachable), `kebab-case` kinds, listings that open with a
count and say how much they held back, `--format json` as exactly one
document, and clap's parse errors as `error[usage]` with exit 2. It renders
text and does no I/O; nothing ever prompts.

## Post-quantum crates

Three crates live beside `ignition` in this repository, with dependencies of
their own so `ignition` keeps its small list:

**`ignition-tls`** — the one place an application makes a TLS connection:
rustls on aws-lc-rs with the hybrid key exchange `X25519MLKEM768` first or
alone, clients trusting the platform, Mozilla's roots, given roots or one
pinned key, a self-signed pair minted for a private network, ureq agents
(feature `ureq`), and `forbidden_uses`, a build rule your workspace's own test
calls so that nothing else in it builds a TLS config.

**`ignition-age`** — encrypt to an age key and open again, classical (X25519)
or post-quantum (`mlkem768x25519`), and tell the two apart by a file's header.
`age` is pinned exactly and tested in both directions against Go age 1.4.

**`ignition-wrap`** — wrap a 32-byte key to a post-quantum public key (X-Wing
through HPKE, with HKDF-SHA256 and AES-256-GCM) and open it again: key ids, a
self-lock, and every refusal named. `hpke` is pinned exactly and held to
X-Wing's vectors, the HPKE-PQ vector and its own frozen ones.

## The hook runner

**`ignition-hook`** — the portable part of running a hook: a PowerShell 7
script a program runs for a person, out of process, where they can watch it.
The hook's arguments as one JSON document (its path in `IGNITION_HOOK_INPUT`),
with the old per-argument environment variables kept under a prefix the host
chooses; a run folder (the run script, the arguments, how it ended); the run
script composed from the module, the host's own library and the hook;
launching `pwsh` with a seam for what only the host knows; and reading the result it
hands back (text, data, follow-up steps, a closing question, state). Anything
not valid is refused with its field named. It works on Windows, Linux and
macOS.

**`Ignition.Hooks`** (`crates/ignition-hook/powershell`) — the PowerShell
module every hook imports, versioned with the workspace: a step, its detail,
done or why it stopped; the arguments; one result; finding a tool; and a JSON
command line read as objects, including the document a command prints beside
a failure. The crate carries its files and installs them
into the user's module folder; `packaging/deb/build.sh` packages it for Debian.

One JSON Schema (`crates/ignition-hook/schema/hook.schema.json`) describes
every document, and the feature `conformance` runs sample hooks under real
`pwsh` and checks what they leave against it, so a consumer can prove its
runner, module and schema agree at the tag it pins.

## Install

Each crate is consumed as a git dependency, pinned to a tag:

```toml
[dependencies]
ignition = { git = "https://github.com/caladil/Ignition", tag = "v0.4.3" }
ignition-tls = { git = "https://github.com/caladil/Ignition", tag = "v0.4.3" }
ignition-age = { git = "https://github.com/caladil/Ignition", tag = "v0.4.3" }
ignition-wrap = { git = "https://github.com/caladil/Ignition", tag = "v0.4.3" }
ignition-hook = { git = "https://github.com/caladil/Ignition", tag = "v0.4.3" }
```

For `ignition::axi`, turn its feature on: `features = ["axi"]`. It is off by
default because it is the one module that needs `serde_json`.

`ignition-hook`'s conformance suite needs `features = ["conformance"]`, which
only a consumer's tests should turn on.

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

Version `0.4.1` adds `ignition::axi`, behind its feature; without it,
`ignition` is what `0.4.0` was. `0.4.0` added `ignition-tls` and
`ignition-age`, and `0.3.0` replaced `figment` with an in-house config merge
and dropped several dependencies.

## License

MIT — see `LICENSE.txt`.

## Authorship

Primarily authored by Claude (Anthropic).
