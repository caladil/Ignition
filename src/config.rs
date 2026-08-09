//! Configuration subsystem — see `docs/SPEC-01-Config.md`.
//!
//! Load a strongly-typed config with sane defaults, from a platform-correct
//! location, with the user's file layered over the defaults *per field*. The
//! library owns the mechanics; each consumer owns its schema.
//!
//! The guiding rule: **a broken config degrades to defaults — it never crashes
//! a surface.** A missing file, an unreadable file, malformed content, or a
//! file that overrides only some keys all resolve to a complete, usable config
//! via [`load`]. Callers that want to surface a parse error use [`try_load`].
//!
//! ## Layering (in-house since v0.3.0 — ticket `d4f4bb` A)
//!
//! Four layers, later wins, deep-merged **per leaf**:
//!
//! 1. `C::default()`, serialized;
//! 2. the user's file;
//! 3. `<PREFIX>_` environment variables (opt-in, [`Loader::env_prefix`]);
//! 4. the compile-time **locked** fragment ([`Loader::locked`], ticket
//!    `edf5a4` D) — which the user's file and environment cannot move.
//!
//! The merge is Ignition's own, over `toml_edit` + `serde`; `figment` is gone,
//! and with it the foreign error type `ConfigError::Parse` used to carry.
//! Because the merge is ours, it records which layer supplied each leaf, which
//! is what lets [`Loader::try_load_reported`] name the keys a user tried to set
//! that the locked layer overrode.
//!
//! ## Reloading (since v0.3.0 — ticket `c38eec` A)
//!
//! Long-lived consumers (a daemon, a server) read the file once at boot and
//! then never again. [`Reloadable`] closes that gap: a cheap-to-read handle over
//! the current value plus a [`reload`](Reloadable::reload) that re-runs all four
//! layers and swaps the result in atomically, **keeping the old value if the new
//! file does not parse**. The consumer owns the trigger; Ignition starts no
//! thread and watches no file.
//!
//! ## Bounds note (recorded 2026-07-23)
//!
//! SPEC-01 §3 makes `C::default()` "the base layer, serialized." Seeding that
//! layer requires `C: serde::Serialize`, so the public bound is
//! `Serialize + DeserializeOwned + Default` — one bound wider than the §2
//! sketch, which omitted `Serialize`. The SPEC's own example already derives
//! `Serialize`, and the write side ([`Loader::save`]) needs it too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, RwLockReadGuard};

use serde::Serialize;
use serde::de::DeserializeOwned;
use toml_edit::{DocumentMut, Item, Table, TableLike};

/// Errors the configuration subsystem can surface.
///
/// [`load`] never returns these — it degrades to defaults. [`try_load`] returns
/// the read-side variants so a strict caller (e.g. a `--check-config` path) can
/// report a precise, path-anchored message. The write-side variants come from
/// [`Loader::save`] (SPEC-01 §8).
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The platform configuration directory could not be determined.
    #[error("could not determine a platform configuration directory")]
    NoConfigDir,
    /// The file exists but is not valid TOML, or the layered result does not
    /// fit the consumer's schema (read side).
    ///
    /// `message` is a rendered, Ignition-owned description. It deliberately
    /// carries **no** foreign error type: `figment::Error` used to live here,
    /// which ADR-001 §4 recorded as a violation of "foundations stay hidden
    /// behind Ignition's API" (fixed in v0.3.0, ticket `d4f4bb` A).
    #[error("failed to parse config file at {path}: {message}")]
    Parse { path: PathBuf, message: String },
    /// A filesystem operation failed while reading (§3) or saving (§8) — for
    /// example a config file that exists but cannot be read.
    #[error("failed to read or write config file at {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The existing user file could not be parsed as an editable document
    /// during a format-preserving save (write side, §8).
    #[error("failed to parse existing config file at {path} for editing")]
    Edit {
        path: PathBuf,
        #[source]
        source: toml_edit::TomlError,
    },
    /// The config value could not be serialized to TOML (write side, §8;
    /// also raised if `C::default()` itself cannot seed the base layer).
    #[error("failed to serialize config to TOML")]
    Serialize(#[source] toml_edit::ser::Error),
}

/// What [`Loader::try_load_reported`] observed while layering, beyond the
/// config value itself (ticket `edf5a4` D).
///
/// Ignition deliberately does **not** log any of this: configuration is loaded
/// *before* logging is initialized, so a message emitted here would go nowhere.
/// The consumer warns once, after `logging::init`.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct LoadReport {
    /// Dotted key paths that the user's file or the environment set and that
    /// the locked layer (§3, layer 4) then overrode. Empty when no locked
    /// fragment is configured, or when nobody tried to move one.
    pub ignored_overrides: Vec<String>,
}

/// Zero-config front door: load `C`, always returning a complete value.
///
/// Equivalent to `Loader::new(app_name).load()`. Any error (missing config
/// directory, unreadable or malformed file) degrades to `C::default()`.
pub fn load<C>(app_name: &str) -> C
where
    C: Serialize + DeserializeOwned + Default,
{
    Loader::new(app_name).load()
}

/// Fallible front door: load `C`, surfacing a [`ConfigError`] instead of
/// degrading. Equivalent to `Loader::new(app_name).try_load()`.
pub fn try_load<C>(app_name: &str) -> Result<C, ConfigError>
where
    C: Serialize + DeserializeOwned + Default,
{
    Loader::new(app_name).try_load()
}

/// The resolved config file location for `app_name`, or `None` if the platform
/// config directory cannot be determined. Consumers use this to place files
/// next to the config (for example, logs — SPEC-02 §3).
pub fn config_path(app_name: &str) -> Option<PathBuf> {
    Loader::new(app_name).config_path()
}

/// A compile-time TOML fragment whose keys the user cannot move, parsed once
/// at [`Loader::locked`] time (ticket `edf5a4` D).
#[derive(Debug, Clone)]
struct LockedLayer {
    doc: DocumentMut,
    /// Every *leaf* path the fragment names. Locking is per-leaf: a fragment
    /// naming `code_lifetime` under `[pairing]` locks that key, not the table.
    leaf_paths: Vec<Vec<String>>,
}

/// Which layer last supplied a given leaf. Recorded by the merge so the locked
/// layer can report the overrides it ignored (ticket `edf5a4` D) — and so a
/// future `config explain` has the data it needs (ticket `d4f4bb`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Defaults,
    File,
    Env,
    Locked,
}

/// Builder covering everything beyond the [`load`]/[`try_load`] common case.
///
/// Defaults keep the common case trivial: TOML format, no env layering,
/// platform directory, no override, no locked fragment.
///
/// ```no_run
/// # use serde::{Serialize, Deserialize};
/// # #[derive(Serialize, Deserialize, Default)]
/// # struct MyConfig { theme: String }
/// let cfg: MyConfig = ignition::config::Loader::new("myapp")
///     .env_prefix("MYAPP")   // opt in to env layering
///     .portable(false)       // next-to-exe vs platform dir
///     .load();
/// ```
#[derive(Debug, Clone)]
pub struct Loader {
    app_name: String,
    env_prefix: Option<String>,
    portable: bool,
    path_override: Option<PathBuf>,
    locked: Option<LockedLayer>,
    /// The environment seam (ticket `d4f4bb` A). `None` means "read the real
    /// process environment"; `Some` is an injected set, which is how tests
    /// exercise env layering without mutating the process environment (which
    /// is `unsafe` in edition 2024, and forbidden in this crate).
    env_vars: Option<Vec<(String, String)>>,
}

impl Loader {
    /// Start a loader for `app_name` with the trivial-case defaults.
    pub fn new(app_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
            env_prefix: None,
            portable: false,
            path_override: None,
            locked: None,
            env_vars: None,
        }
    }

    /// Opt in to layering `<PREFIX>_`-prefixed environment variables over the
    /// file. Nested keys use a `__` separator (e.g. `MYAPP_LOGGING__LEVEL`
    /// maps to `logging.level`).
    pub fn env_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.env_prefix = Some(prefix.into());
        self
    }

    /// Supply the environment explicitly instead of reading the process
    /// environment (the **env seam**, ticket `d4f4bb` A).
    ///
    /// Without this, the env layer reads [`std::env::vars`]. With it, only the
    /// pairs given are considered — which lets a consumer's tests exercise env
    /// layering deterministically, in parallel, without mutating the process
    /// environment. [`env_prefix`](Self::env_prefix) still gates whether the
    /// layer applies at all.
    ///
    /// ```
    /// # use serde::{Serialize, Deserialize};
    /// # #[derive(Serialize, Deserialize, Default)]
    /// # struct MyConfig { #[serde(default)] theme: String }
    /// let cfg: MyConfig = ignition::config::Loader::new("myapp")
    ///     .path_override("/nonexistent/ignition-doctest/config.toml")
    ///     .env_prefix("MYAPP")
    ///     .env_vars([("MYAPP_THEME", "hacker")])
    ///     .load();
    /// assert_eq!(cfg.theme, "hacker");
    /// ```
    pub fn env_vars<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.env_vars = Some(
            vars.into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        );
        self
    }

    /// Supply a compile-time TOML fragment whose keys the user's file and
    /// environment **cannot** override (ticket `edf5a4` D, SPEC-01 §3).
    ///
    /// The fragment is merged last, after the environment, and per *leaf*: a
    /// fragment naming `code_lifetime` under `[pairing]` locks that one key and
    /// leaves its siblings user-settable. [`save`](Self::save) never writes a
    /// locked key back to the user's file, and
    /// [`try_load_reported`](Self::try_load_reported) names any locked key the
    /// user tried to set.
    ///
    /// The `&'static str` bound is the point: this is
    /// `include_str!("../config/locked.toml")` or a literal, never a runtime
    /// value, so the locked key set is statically known.
    ///
    /// # Panics
    ///
    /// If `fragment` is not valid TOML. This is the one carve-out from
    /// SPEC-01 §1's degrade-never-crash rule: that rule is a promise about
    /// *untrusted* input, and a compile-time fragment is the programmer's
    /// error, not the user's (ticket `edf5a4` D).
    ///
    /// ```
    /// # use serde::{Serialize, Deserialize};
    /// # #[derive(Serialize, Deserialize, Default)]
    /// # struct Pairing { code_lifetime: String, hint: String }
    /// # #[derive(Serialize, Deserialize, Default)]
    /// # struct MyConfig { #[serde(default)] pairing: Pairing }
    /// let (cfg, report): (MyConfig, _) = ignition::config::Loader::new("myapp")
    ///     .path_override("/nonexistent/ignition-doctest/config.toml")
    ///     .locked("[pairing]\ncode_lifetime = \"15m\"\n")
    ///     .try_load_reported()?;
    /// assert_eq!(cfg.pairing.code_lifetime, "15m");
    /// assert!(report.ignored_overrides.is_empty());
    /// # Ok::<(), ignition::config::ConfigError>(())
    /// ```
    // `panic` is a warn-level lint crate-wide (Cargo.toml `[lints.clippy]`) and
    // CI runs `-D warnings`; this is the single ruled exception (`edf5a4` D).
    #[allow(clippy::panic)]
    pub fn locked(mut self, fragment: &'static str) -> Self {
        let doc = match fragment.parse::<DocumentMut>() {
            Ok(doc) => doc,
            Err(e) => panic!(
                "ignition::config: the locked fragment is not valid TOML: {e}\n\
                 A locked fragment is compiled into the application, not supplied \
                 by the user, so this is a programmer error and is not degraded \
                 (Athena ticket edf5a4, option D)."
            ),
        };
        let mut leaves = Vec::new();
        collect_leaves(doc.as_table(), &mut Vec::new(), &mut leaves);
        self.locked = Some(LockedLayer {
            leaf_paths: leaves.into_iter().map(|(path, _)| path).collect(),
            doc,
        });
        self
    }

    /// Resolve the config next to the executable (portable install) instead of
    /// the platform configuration directory.
    pub fn portable(mut self, yes: bool) -> Self {
        self.portable = yes;
        self
    }

    /// Use an explicit path verbatim, bypassing platform/portable resolution.
    /// This is also the test seam (mirroring Athena's `ATHENA_CONFIG_PATH`), so
    /// tests never touch a real user's config. A leading `~` is expanded.
    pub fn path_override(mut self, path: impl Into<PathBuf>) -> Self {
        self.path_override = Some(path.into());
        self
    }

    /// The resolved config file path, or `None` when the platform config
    /// directory is needed but unavailable.
    pub fn config_path(&self) -> Option<PathBuf> {
        if let Some(p) = &self.path_override {
            return Some(expand_tilde(p));
        }
        let base = if self.portable {
            let exe = std::env::current_exe().ok()?;
            exe.parent()?.to_path_buf()
        } else {
            dirs::config_dir()?.join(&self.app_name)
        };
        Some(base.join("config.toml"))
    }

    /// Load `C`, degrading to `C::default()` on any error.
    pub fn load<C>(&self) -> C
    where
        C: Serialize + DeserializeOwned + Default,
    {
        self.try_load().unwrap_or_default()
    }

    /// Load `C`, surfacing a [`ConfigError`] instead of degrading.
    pub fn try_load<C>(&self) -> Result<C, ConfigError>
    where
        C: Serialize + DeserializeOwned + Default,
    {
        self.try_load_reported().map(|(cfg, _)| cfg)
    }

    /// Load `C` together with a [`LoadReport`] describing what the layering
    /// ignored (ticket `edf5a4` D).
    ///
    /// Identical to [`try_load`](Self::try_load) except that it also hands back
    /// the locked keys the user's file or environment tried to set. Ignition
    /// cannot warn about them itself — config is loaded before logging exists —
    /// so the consumer warns once after `logging::init`.
    pub fn try_load_reported<C>(&self) -> Result<(C, LoadReport), ConfigError>
    where
        C: Serialize + DeserializeOwned + Default,
    {
        let path = self.config_path();
        // A strict caller wants to know if we could not even locate where the
        // config should live. `load` swallows this into a default.
        if path.is_none() && self.path_override.is_none() && !self.portable {
            return Err(ConfigError::NoConfigDir);
        }

        let mut root = Table::new();
        let mut provenance: BTreeMap<String, Layer> = BTreeMap::new();

        // Layer 1 — defaults, serialized (SPEC-01 §3).
        let defaults =
            toml_edit::ser::to_document(&C::default()).map_err(ConfigError::Serialize)?;
        merge_layer(
            &mut root,
            defaults.as_table(),
            Layer::Defaults,
            &mut provenance,
        );

        // Layer 2 — the user's file. A missing file is a no-op.
        if let Some(p) = &path {
            match std::fs::read_to_string(p) {
                Ok(text) => {
                    let doc = text
                        .parse::<DocumentMut>()
                        .map_err(|source| ConfigError::Parse {
                            path: p.clone(),
                            message: source.to_string(),
                        })?;
                    merge_layer(&mut root, doc.as_table(), Layer::File, &mut provenance);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(ConfigError::Io {
                        path: p.clone(),
                        source,
                    });
                }
            }
        }

        // Layer 3 — `<PREFIX>_` environment variables, opt-in via the builder.
        if let Some(prefix) = &self.env_prefix {
            let env = self.env_layer(prefix);
            merge_layer(&mut root, &env, Layer::Env, &mut provenance);
        }

        // Layer 4 — the locked fragment. Merged last: it beats the file *and*
        // the environment (ticket `edf5a4` D).
        let mut report = LoadReport::default();
        if let Some(locked) = &self.locked {
            for leaf in &locked.leaf_paths {
                let dotted = leaf.join(".");
                if matches!(provenance.get(&dotted), Some(Layer::File | Layer::Env)) {
                    report.ignored_overrides.push(dotted);
                }
            }
            merge_layer(
                &mut root,
                locked.doc.as_table(),
                Layer::Locked,
                &mut provenance,
            );
        }

        let mut merged = DocumentMut::new();
        *merged.as_table_mut() = root;
        let cfg =
            toml_edit::de::from_document::<C>(merged).map_err(|source| ConfigError::Parse {
                path: path.unwrap_or_default(),
                message: source.to_string(),
            })?;
        Ok((cfg, report))
    }

    /// Load `C` into a [`Reloadable`] handle, degrading to `C::default()` on
    /// any error exactly as [`load`](Self::load) does (ticket `c38eec` A).
    ///
    /// The loader is kept inside the handle, so every later
    /// [`reload`](Reloadable::reload) re-runs the *same* four layers — including
    /// the compile-time locked fragment, which a reload must never drop.
    ///
    /// ```
    /// # use serde::{Serialize, Deserialize};
    /// # #[derive(Serialize, Deserialize, Default)]
    /// # struct MyConfig { #[serde(default)] theme: String }
    /// let handle = ignition::config::Loader::new("myapp")
    ///     .path_override("/nonexistent/ignition-doctest/config.toml")
    ///     .reloadable::<MyConfig>();
    /// assert_eq!(handle.get().theme, "");
    /// // The consumer owns the trigger — a signal, an admin endpoint, a timer.
    /// handle.reload().expect("no file is not an error");
    /// ```
    pub fn reloadable<C>(&self) -> Reloadable<C>
    where
        C: Serialize + DeserializeOwned + Default,
    {
        Reloadable::new(self.clone(), self.load::<C>())
    }

    /// Load `C` into a [`Reloadable`] handle, surfacing a [`ConfigError`]
    /// instead of degrading — the [`try_load`](Self::try_load) analogue.
    pub fn try_reloadable<C>(&self) -> Result<Reloadable<C>, ConfigError>
    where
        C: Serialize + DeserializeOwned + Default,
    {
        self.try_reloadable_reported().map(|(handle, _)| handle)
    }

    /// Load `C` into a [`Reloadable`] handle together with the initial
    /// [`LoadReport`] — the [`try_load_reported`](Self::try_load_reported)
    /// analogue, and the entry point a daemon that locks values wants.
    pub fn try_reloadable_reported<C>(&self) -> Result<(Reloadable<C>, LoadReport), ConfigError>
    where
        C: Serialize + DeserializeOwned + Default,
    {
        let (cfg, report) = self.try_load_reported::<C>()?;
        Ok((Reloadable::new(self.clone(), cfg), report))
    }

    /// Write `cfg` back to the resolved config path, **preserving the user's
    /// existing formatting** — comments, key order, and unrelated keys survive
    /// (SPEC-01 §8, modeled on Athena v0.5.0's `save_overridable`).
    ///
    /// The keys present in `cfg` overwrite their counterparts in the file;
    /// everything else in the file is left untouched. A file that does not yet
    /// exist (and its parent directory) is created.
    ///
    /// **Locked keys are skipped** ([`locked`](Self::locked), ticket `edf5a4`
    /// D). Without this, the first settings write would stamp the fixed value
    /// into `config.toml`, where a user would edit it and be silently ignored —
    /// exactly the trap the locked layer exists to prevent. Keys the *user*
    /// already put in the file are left alone, as everything unrecognized is:
    /// `save` never deletes the user's content, and the ignored override is
    /// reported by [`try_load_reported`](Self::try_load_reported) instead.
    pub fn save<C>(&self, cfg: &C) -> Result<(), ConfigError>
    where
        C: Serialize,
    {
        let path = self.config_path().ok_or(ConfigError::NoConfigDir)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                path: path.clone(),
                source,
            })?;
        }

        // Load the existing document (editable, format-preserving), or start
        // from an empty one.
        let existing = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(source) => {
                return Err(ConfigError::Io {
                    path: path.clone(),
                    source,
                });
            }
        };
        let mut doc = existing
            .parse::<toml_edit::DocumentMut>()
            .map_err(|source| ConfigError::Edit {
                path: path.clone(),
                source,
            })?;

        // Serialize the config, then merge it key-by-key into the document so
        // formatting on untouched keys is preserved.
        let mut incoming = toml_edit::ser::to_document(cfg).map_err(ConfigError::Serialize)?;
        if let Some(locked) = &self.locked {
            for leaf in &locked.leaf_paths {
                prune_path(incoming.as_table_mut(), leaf);
            }
        }
        merge_table(doc.as_table_mut(), incoming.as_table());

        std::fs::write(&path, doc.to_string()).map_err(|source| ConfigError::Io { path, source })
    }

    /// Build the environment layer as a TOML table: `<PREFIX>_` is stripped,
    /// `__` separates nested keys, and the remainder is lowercased
    /// (`MYAPP_LOGGING__LEVEL` → `logging.level`).
    fn env_layer(&self, prefix: &str) -> Table {
        let full = format!("{prefix}_");
        let mut pairs = self.env_pairs();
        // Process-environment iteration order is unspecified; sort so that two
        // variables mapping to the same key resolve deterministically.
        pairs.sort();

        let mut table = Table::new();
        for (key, raw) in pairs {
            let bytes = key.as_bytes();
            if bytes.len() <= full.len()
                || !bytes[..full.len()].eq_ignore_ascii_case(full.as_bytes())
            {
                continue;
            }
            let path: Vec<String> = key[full.len()..]
                .split("__")
                .map(str::to_ascii_lowercase)
                .collect();
            if path.iter().any(String::is_empty) {
                continue;
            }
            set_leaf(&mut table, &path, Item::Value(parse_env_value(&raw)));
        }
        table
    }

    /// The environment the loader should read: the injected seam if one was
    /// supplied, otherwise the real process environment.
    fn env_pairs(&self) -> Vec<(String, String)> {
        match &self.env_vars {
            Some(pairs) => pairs.clone(),
            None => std::env::vars().collect(),
        }
    }
}

// --- The reload handle (v0.3.0, ticket `c38eec` A) --------------------------

/// A cheap-to-read handle over the current config value, with an explicit
/// [`reload`](Self::reload) the consumer triggers (ticket `c38eec` A).
///
/// Built by [`Loader::reloadable`], [`Loader::try_reloadable`] or
/// [`Loader::try_reloadable_reported`]. Cloning is an `Arc` bump: clone one into
/// every component that needs the live value, and they all observe the same
/// swap. This is the propagation half of the ticket — an API that merely returns
/// a fresh value leaves every consumer to hand-roll this.
///
/// **What Ignition does and does not promise.** It re-reads, re-layers,
/// validates and swaps atomically. It does **not** decide which of *your* fields
/// are safe to change on a running process — a log level is, a database location
/// is not. That classification belongs to the consumer, because the schema does
/// (SPEC-01 §2).
///
/// ## Reading
///
/// [`get`](Self::get) takes a read lock and clones an `Arc`. Nothing is
/// re-parsed and no file is touched, so it is safe on a hot path; hold the
/// returned `Arc<C>` for the duration of a unit of work rather than calling
/// `get` per field, and that work sees one consistent snapshot.
///
/// ## Reloading
///
/// ```no_run
/// # use serde::{Serialize, Deserialize};
/// # #[derive(Serialize, Deserialize, Default)]
/// # struct MyConfig { #[serde(default)] logging: ignition::logging::LogConfig }
/// let handle = ignition::config::Loader::new("myapp").reloadable::<MyConfig>();
/// let guard = ignition::logging::init("myapp", &handle.get().logging)?;
/// let level = guard.level_handle();
///
/// // …later, on whatever trigger the consumer owns (SIGHUP, an admin verb, a
/// // timer). Two lines are the whole of live `logging.level`:
/// let cfg = handle.reload()?;
/// level.set_level(cfg.logging.level.as_deref());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// A failed reload leaves the handle holding its last good value and returns the
/// error: a daemon that reloads into a typo keeps running on the config it had
/// (SPEC-01 §1 applied to reload).
pub struct Reloadable<C> {
    inner: Arc<Shared<C>>,
}

/// The state one family of cloned [`Reloadable`] handles shares.
struct Shared<C> {
    /// The loader that produced the current value, kept so a reload re-runs the
    /// *same* four layers — same path, same env seam, same locked fragment.
    loader: Loader,
    /// The current value. `RwLock<Arc<C>>` rather than `RwLock<C>`: a reader
    /// clones the `Arc` and drops the lock immediately, and a writer swaps the
    /// whole pointer, so a reader sees either the entire old value or the entire
    /// new one and never a mixture. `std` only — no new dependency (`c38eec` A).
    current: RwLock<Arc<C>>,
}

impl<C> Clone for Reloadable<C> {
    /// An `Arc` bump. Derived `Clone` would demand `C: Clone`, which the handle
    /// does not need — the value is shared, never copied.
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<C> Reloadable<C> {
    fn new(loader: Loader, initial: C) -> Self {
        Self {
            inner: Arc::new(Shared {
                loader,
                current: RwLock::new(Arc::new(initial)),
            }),
        }
    }

    /// The current value — cheap enough for a hot path.
    ///
    /// Never re-reads the file and never re-parses; it is a read lock plus an
    /// `Arc` clone. The returned snapshot stays valid even if another thread
    /// reloads while it is held.
    #[must_use]
    pub fn get(&self) -> Arc<C> {
        Arc::clone(&self.read())
    }

    /// The loader behind this handle, for [`save`](Loader::save),
    /// [`config_path`](Loader::config_path), or a one-off [`load`](Loader::load)
    /// that must use the same path, env seam and locked fragment.
    #[must_use]
    pub fn loader(&self) -> &Loader {
        &self.inner.loader
    }

    /// Take the read lock, recovering from poisoning rather than panicking: a
    /// panic in some other thread must not make the config unreadable here (the
    /// same rule the log writer follows, and the same reason `panic` is a
    /// warn-level lint in this crate).
    fn read(&self) -> RwLockReadGuard<'_, Arc<C>> {
        self.inner
            .current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl<C> Reloadable<C>
where
    C: Serialize + DeserializeOwned + Default,
{
    /// Re-run all four layers and swap the result in atomically, returning the
    /// new value.
    ///
    /// On any error — a malformed file, a schema mismatch, an unreadable file —
    /// **the handle keeps the value it had** and the error is returned for the
    /// consumer to log. Nothing is partially applied: the new value is only
    /// built once the whole load has succeeded.
    pub fn reload(&self) -> Result<Arc<C>, ConfigError> {
        self.reload_reported().map(|(cfg, _)| cfg)
    }

    /// [`reload`](Self::reload) plus the [`LoadReport`] for this pass — the
    /// locked keys the user's file or environment tried to set (ticket
    /// `edf5a4` D). Unlike at startup, the consumer *can* log these
    /// immediately: by reload time, logging is up.
    pub fn reload_reported(&self) -> Result<(Arc<C>, LoadReport), ConfigError> {
        // Load first, entirely, and only then take the write lock. An error
        // returns here, before anything is swapped, which is what keeps the last
        // good value in place (`c38eec` A).
        let (cfg, report) = self.inner.loader.try_load_reported::<C>()?;
        let next = Arc::new(cfg);
        {
            let mut slot = self
                .inner
                .current
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = Arc::clone(&next);
        }
        Ok((next, report))
    }
}

impl<C> std::fmt::Debug for Reloadable<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reloadable")
            .field("path", &self.inner.loader.config_path())
            .field("handles", &Arc::strong_count(&self.inner))
            .finish()
    }
}

/// Interpret an environment variable's value as TOML where it plausibly is one
/// (`14`, `true`, `["a", "b"]`), falling back to a plain string. Environment
/// variables are untyped, and the consumer's schema expects `u8`s and `bool`s.
fn parse_env_value(raw: &str) -> toml_edit::Value {
    raw.trim()
        .parse::<toml_edit::Value>()
        .unwrap_or_else(|_| toml_edit::Value::from(raw))
}

// --- The layering merge (in-house since v0.3.0, ticket `d4f4bb` A) ----------

/// Flatten `table` into its *leaf* paths. A leaf is anything that is not a
/// non-empty table (a scalar, an array, an array-of-tables, or an empty table);
/// both `[a.b]` and `a = { b = 1 }` flatten to the same path, which is what
/// makes the merge per-field regardless of how either side spelled it.
fn collect_leaves(
    table: &dyn TableLike,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Item)>,
) {
    for (key, item) in table.iter() {
        if item.is_none() {
            continue;
        }
        prefix.push(key.to_string());
        match item.as_table_like() {
            Some(sub) if !sub.is_empty() => collect_leaves(sub, prefix, out),
            _ => out.push((prefix.clone(), item.clone())),
        }
        prefix.pop();
    }
}

/// Set one leaf, creating intermediate tables as needed. An existing scalar (or
/// inline table) in the path is promoted to a table, carrying its own entries
/// over so nothing already merged is lost.
fn set_leaf(table: &mut Table, path: &[String], item: Item) {
    let Some((head, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        table.insert(head, item);
        return;
    }
    if !table.get(head).is_some_and(Item::is_table) {
        let mut promoted = Table::new();
        if let Some(existing) = table.get(head).and_then(Item::as_table_like) {
            for (k, v) in existing.iter() {
                promoted.insert(k, v.clone());
            }
        }
        table.insert(head, Item::Table(promoted));
    }
    if let Some(sub) = table.get_mut(head).and_then(Item::as_table_mut) {
        set_leaf(sub, rest, item);
    }
}

/// Deep-merge one layer into the accumulating tree, recording which layer
/// supplied each leaf. Later layers win **per leaf**: a nested table overrides
/// only the keys it names, and siblings keep whatever the previous layer gave
/// them.
fn merge_layer(
    root: &mut Table,
    source: &dyn TableLike,
    layer: Layer,
    provenance: &mut BTreeMap<String, Layer>,
) {
    let mut leaves = Vec::new();
    collect_leaves(source, &mut Vec::new(), &mut leaves);
    for (path, item) in leaves {
        provenance.insert(path.join("."), layer);
        set_leaf(root, &path, item);
    }
}

/// Remove one leaf path from a document, and any table the removal left empty.
/// Used by [`Loader::save`] to skip locked keys (ticket `edf5a4` D).
fn prune_path(table: &mut dyn TableLike, path: &[String]) {
    let Some((head, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        table.remove(head);
        return;
    }
    let mut emptied = false;
    if let Some(sub) = table.get_mut(head).and_then(Item::as_table_like_mut) {
        prune_path(sub, rest);
        emptied = sub.is_empty();
    }
    if emptied {
        table.remove(head);
    }
}

// --- The write-side merge (SPEC-01 §8, format-preserving) -------------------

/// Recursively merge `source` into `target`, preserving `target`'s formatting
/// and any keys `source` does not name. Existing keys are updated *in place* so
/// their comments and layout survive; sub-tables merge key-by-key; genuinely
/// new keys are appended.
fn merge_table(target: &mut toml_edit::Table, source: &toml_edit::Table) {
    for (key, src_item) in source.iter() {
        match target.get_mut(key) {
            Some(existing) => merge_item(existing, src_item),
            None => {
                target.insert(key, src_item.clone());
            }
        }
    }
}

/// Merge one incoming item into an existing one. Two table-like items (a `[std]`
/// table or an `{ inline }` table — serialized sub-structs come out inline)
/// merge recursively; anything else is a leaf overwrite that keeps decor.
fn merge_item(target: &mut toml_edit::Item, source: &toml_edit::Item) {
    if target.is_table_like() && source.is_table_like() {
        let incoming: Vec<(String, toml_edit::Item)> = source
            .as_table_like()
            .map(|tl| tl.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
            .unwrap_or_default();
        if let Some(tgt) = target.as_table_like_mut() {
            for (k, v) in incoming {
                match tgt.get_mut(&k) {
                    Some(existing) => merge_item(existing, &v),
                    None => {
                        tgt.insert(&k, v);
                    }
                }
            }
        }
        return;
    }
    overwrite_leaf(target, source);
}

/// Replace a leaf value while preserving the existing value's decor (notably an
/// inline `# comment` after it). The key's own leading decor is preserved by
/// the caller mutating the item in place rather than re-inserting the key.
fn overwrite_leaf(target: &mut toml_edit::Item, source: &toml_edit::Item) {
    match (target.as_value(), source.as_value()) {
        (Some(old), Some(new)) => {
            let mut next = new.clone();
            let decor = next.decor_mut();
            if let Some(prefix) = old.decor().prefix() {
                decor.set_prefix(prefix.clone());
            }
            if let Some(suffix) = old.decor().suffix() {
                decor.set_suffix(suffix.clone());
            }
            *target = toml_edit::Item::Value(next);
        }
        _ => *target = source.clone(),
    }
}

/// Expand a leading `~` (or `~/`, `~\`) to the user's home directory. Any other
/// path is returned unchanged.
pub(crate) fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\'))
        && let Some(home) = dirs::home_dir()
    {
        let rest = rest.trim_start_matches(['/', '\\']);
        return if rest.is_empty() {
            home
        } else {
            home.join(rest)
        };
    }
    path.to_path_buf()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use std::io::Write;

    // A representative consumer schema, echoing the SPEC-01 §2 example: a few
    // scalars plus an embedded nested sub-schema, to exercise deep per-field
    // layering the way Athena's config-layering corpus does.
    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct Nested {
        #[serde(default)]
        level: String,
        #[serde(default)]
        keep: u32,
    }
    impl Default for Nested {
        fn default() -> Self {
            Self {
                level: "info".into(),
                keep: 5,
            }
        }
    }

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct TestConfig {
        #[serde(default)]
        theme: String,
        #[serde(default)]
        font_size: u8,
        #[serde(default)]
        nested: Nested,
    }
    impl Default for TestConfig {
        fn default() -> Self {
            Self {
                theme: "dark".into(),
                font_size: 12,
                nested: Nested::default(),
            }
        }
    }

    fn write_file(dir: &tempfile::TempDir, contents: &str) -> PathBuf {
        let path = dir.path().join("config.toml");
        let mut f = std::fs::File::create(&path).expect("create temp config");
        f.write_all(contents.as_bytes()).expect("write temp config");
        path
    }

    fn loader(path: &Path) -> Loader {
        Loader::new("testapp").path_override(path)
    }

    // --- Layering corpus (ported semantics from Athena config.rs @ v0.5.0) ---

    #[test]
    fn missing_file_yields_all_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("does-not-exist.toml");
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg, TestConfig::default());
    }

    #[test]
    fn partial_file_overrides_only_named_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\n");
        let cfg: TestConfig = loader(&path).load();
        // Named key changed...
        assert_eq!(cfg.theme, "light");
        // ...siblings keep their defaults.
        assert_eq!(cfg.font_size, 12);
        assert_eq!(cfg.nested, Nested::default());
    }

    #[test]
    fn nested_table_deep_merges_per_field() {
        let dir = tempfile::tempdir().unwrap();
        // User sets only nested.level; nested.keep must keep its default.
        let path = write_file(&dir, "[nested]\nlevel = \"debug\"\n");
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg.nested.level, "debug");
        assert_eq!(
            cfg.nested.keep, 5,
            "sibling key inside a table kept default"
        );
        assert_eq!(cfg.theme, "dark", "top-level sibling kept default");
    }

    #[test]
    fn malformed_file_degrades_in_load_but_errors_in_try_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "this is = = not valid toml\n");
        // load() degrades...
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg, TestConfig::default());
        // ...try_load() reports a path-anchored parse error.
        let err = loader(&path).try_load::<TestConfig>().unwrap_err();
        match err {
            ConfigError::Parse { path: p, .. } => assert_eq!(p, path),
            other => panic!("expected Parse, got {other:?}"),
        }
    }

    #[test]
    fn env_layer_overrides_file_when_prefix_set() {
        // The env seam (`d4f4bb` A) injects the environment explicitly, so the
        // process environment is never mutated (`unsafe`, and forbidden here).
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\nfont_size = 14\n");
        let cfg: TestConfig = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("TESTAPPX")
            .env_vars([
                ("TESTAPPX_THEME", "hacker"),
                ("TESTAPPX_NESTED__LEVEL", "trace"),
            ])
            .load();
        assert_eq!(cfg.theme, "hacker", "env overrides file");
        assert_eq!(cfg.font_size, 14, "file value kept where env is silent");
        assert_eq!(cfg.nested.level, "trace", "nested env key deep-merged");
    }

    #[test]
    fn env_not_applied_without_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\n");
        let cfg: TestConfig = Loader::new("testapp")
            .path_override(&path)
            .env_vars([("TESTAPPY_THEME", "ignored")])
            .load();
        assert_eq!(cfg.theme, "light", "env ignored when no prefix opted in");
    }

    #[test]
    fn explicit_path_override_used_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"verbatim\"\n");
        assert_eq!(loader(&path).config_path(), Some(path.clone()));
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg.theme, "verbatim");
    }

    #[test]
    fn config_path_is_under_app_name_by_default() {
        let p = Loader::new("testapp").config_path();
        // On any platform with a config dir, the path ends .../testapp/config.toml.
        if let Some(p) = p {
            assert!(p.ends_with("testapp/config.toml") || p.ends_with("testapp\\config.toml"));
        }
    }

    #[test]
    fn expand_tilde_expands_leading_home() {
        if let Some(home) = dirs::home_dir() {
            assert_eq!(expand_tilde(Path::new("~")), home);
            assert_eq!(expand_tilde(Path::new("~/sub")), home.join("sub"));
        }
        // A non-tilde path is untouched.
        assert_eq!(
            expand_tilde(Path::new("/etc/thing")),
            PathBuf::from("/etc/thing")
        );
        // A tilde mid-path is not expanded.
        assert_eq!(expand_tilde(Path::new("/a/~/b")), PathBuf::from("/a/~/b"));
    }

    // --- Write side (SPEC-01 §8): format-preserving round-trip ---

    #[test]
    fn save_preserves_comments_and_unrelated_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(
            &dir,
            "# top comment, must survive\n\
             theme = \"light\"  # inline note on theme\n\
             \n\
             # a key Ignition's schema knows nothing about\n\
             custom_user_key = 42\n\
             \n\
             [nested]\n\
             # comment inside nested\n\
             level = \"warn\"\n",
        );

        // Change only theme + nested.level; everything else must be preserved.
        let updated = TestConfig {
            theme: "midnight".into(),
            font_size: 12,
            nested: Nested {
                level: "debug".into(),
                keep: 5,
            },
        };
        loader(&path).save(&updated).expect("save round-trip");

        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("# top comment, must survive"),
            "top comment lost:\n{after}"
        );
        assert!(
            after.contains("# a key Ignition's schema knows nothing about"),
            "unrelated comment lost"
        );
        assert!(
            after.contains("custom_user_key = 42"),
            "unrelated key lost:\n{after}"
        );
        assert!(
            after.contains("# comment inside nested"),
            "nested comment lost"
        );
        assert!(after.contains("midnight"), "theme not updated");
        assert!(after.contains("debug"), "nested.level not updated");

        // And the file still round-trips back through the loader to the value.
        let reloaded: TestConfig = loader(&path).load();
        assert_eq!(reloaded.theme, "midnight");
        assert_eq!(reloaded.nested.level, "debug");
        assert_eq!(reloaded.font_size, 12);
    }

    #[test]
    fn save_creates_file_when_absent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.toml");
        assert!(!path.exists());
        let cfg = TestConfig::default();
        Loader::new("testapp")
            .path_override(&path)
            .save(&cfg)
            .unwrap();
        assert!(path.exists());
        let reloaded: TestConfig = Loader::new("testapp").path_override(&path).load();
        assert_eq!(reloaded, cfg);
    }

    // --- Boundary conditions ---

    #[test]
    fn empty_file_yields_defaults() {
        // A 0-byte file is distinct from a missing one; both must degrade to
        // a complete default config.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "");
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg, TestConfig::default());
    }

    #[test]
    fn save_refuses_to_clobber_unparseable_file() {
        // Safety boundary (SPEC-01 §8.1): a user file that is not valid TOML
        // must NOT be silently destroyed by save — it returns Edit and leaves
        // the file byte-for-byte intact.
        let dir = tempfile::tempdir().unwrap();
        let original = "this is = = not valid toml\n";
        let path = write_file(&dir, original);
        let err = loader(&path).save(&TestConfig::default()).unwrap_err();
        assert!(matches!(err, ConfigError::Edit { .. }), "got {err:?}");
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            after, original,
            "save must not destroy a file it cannot parse"
        );
    }

    #[test]
    fn portable_path_resolves_next_to_exe() {
        // Boundary: portable mode resolves next to the executable, not under
        // the platform config dir / app_name.
        let exe = std::env::current_exe().unwrap();
        let p = Loader::new("testapp").portable(true).config_path().unwrap();
        assert_eq!(p, exe.parent().unwrap().join("config.toml"));
    }

    #[test]
    fn save_deep_merges_three_levels_preserving_a_deep_comment() {
        // Exercises the hand-written recursive merge past two levels: a comment
        // on a sibling three tables deep must survive a partial update.
        #[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
        struct L3 {
            a: String,
            b: String,
        }
        #[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
        struct L2 {
            name: String,
            deep: L3,
        }
        #[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
        struct L1 {
            top: String,
            mid: L2,
        }

        let dir = tempfile::tempdir().unwrap();
        let path = write_file(
            &dir,
            "top = \"t\"\n\
             \n\
             [mid]\n\
             name = \"m\"\n\
             \n\
             [mid.deep]\n\
             # deep sibling comment must survive\n\
             a = \"old-a\"\n\
             b = \"keep-b\"\n",
        );

        // Change only mid.deep.a; mid.deep.b and every comment must remain.
        let updated = L1 {
            top: "t".into(),
            mid: L2 {
                name: "m".into(),
                deep: L3 {
                    a: "new-a".into(),
                    b: "keep-b".into(),
                },
            },
        };
        Loader::new("deepapp")
            .path_override(&path)
            .save(&updated)
            .unwrap();

        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("# deep sibling comment must survive"),
            "deep comment lost:\n{after}"
        );
        assert!(after.contains("new-a"), "mid.deep.a not updated:\n{after}");
        assert!(after.contains("keep-b"), "mid.deep.b clobbered:\n{after}");

        let reloaded: L1 = Loader::new("deepapp").path_override(&path).load();
        assert_eq!(reloaded, updated);
    }

    // --- v0.3.0: the in-house merge (`d4f4bb` A) ---

    #[test]
    fn env_seam_reads_only_injected_pairs_not_process_env() {
        // The seam is total: with `env_vars` supplied the real process
        // environment is not consulted at all, so an injected *empty* set
        // applies nothing even though the process environment is full.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.toml");
        let cfg: TestConfig = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("CARGO") // would match real vars without the seam
            .env_vars(Vec::<(String, String)>::new())
            .load();
        assert_eq!(
            cfg,
            TestConfig::default(),
            "injected empty env applies nothing"
        );
    }

    #[test]
    fn env_defaults_to_the_process_environment() {
        // Without the seam, the env layer reads `std::env::vars()`. Cargo sets
        // CARGO_PKG_NAME for the test binary; guard so this can never fail
        // spuriously under another harness.
        if std::env::var("CARGO_PKG_NAME").is_err() {
            return;
        }
        #[derive(Debug, Default, Serialize, Deserialize)]
        struct Probe {
            #[serde(default)]
            pkg_name: String,
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.toml");
        let probe: Probe = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("CARGO")
            .load();
        assert_eq!(probe.pkg_name, "ignition");
    }

    #[test]
    fn env_values_are_typed_not_only_strings() {
        // Environment variables are untyped; a `u8` field must still accept
        // `FONT_SIZE=20`, and a non-TOML token must still land as a string.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.toml");
        let cfg: TestConfig = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("TESTAPPT")
            .env_vars([
                ("TESTAPPT_FONT_SIZE", "20"),
                ("TESTAPPT_NESTED__KEEP", "9"),
                ("TESTAPPT_THEME", "solarized-light"),
            ])
            .load();
        assert_eq!(cfg.font_size, 20);
        assert_eq!(cfg.nested.keep, 9);
        assert_eq!(cfg.theme, "solarized-light");
    }

    #[test]
    fn arrays_replace_wholesale_rather_than_appending() {
        // Deep merge recurses into tables only; an array is a leaf, so a user
        // value replaces the default outright (figment's semantics, preserved).
        #[derive(Debug, Serialize, Deserialize, PartialEq)]
        struct WithList {
            #[serde(default)]
            items: Vec<String>,
        }
        impl Default for WithList {
            fn default() -> Self {
                Self {
                    items: vec!["a".into(), "b".into(), "c".into()],
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "items = [\"z\"]\n");
        let cfg: WithList = Loader::new("listapp").path_override(&path).load();
        assert_eq!(cfg.items, vec!["z".to_string()]);
    }

    #[test]
    fn inline_table_in_file_merges_with_default_table() {
        // The user may spell a table either way; both flatten to the same leaf
        // paths, so `nested = { level = "warn" }` must behave like `[nested]`.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "nested = { level = \"warn\" }\n");
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg.nested.level, "warn");
        assert_eq!(
            cfg.nested.keep, 5,
            "sibling inside an inline table kept default"
        );
    }

    #[test]
    fn schema_mismatch_surfaces_as_parse_error() {
        // A file that parses as TOML but does not fit `C` is still a read-side
        // Parse error (figment folded both into one variant; so do we).
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "font_size = \"enormous\"\n");
        let err = loader(&path).try_load::<TestConfig>().unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }), "got {err:?}");
        let cfg: TestConfig = loader(&path).load();
        assert_eq!(cfg, TestConfig::default(), "load still degrades");
    }

    // --- v0.3.0: the locked layer (`edf5a4` D) ---

    const LOCKED: &str = "[nested]\nlevel = \"error\"\n";

    #[test]
    fn locked_beats_defaults_file_and_env_in_one_load() {
        // Four-layer precedence in a single load: each layer visibly wins over
        // the one before it, and locked wins over all three.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(
            &dir,
            "theme = \"light\"\nfont_size = 14\n[nested]\nlevel = \"debug\"\n",
        );
        let cfg: TestConfig = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("TESTAPPL")
            .env_vars([
                ("TESTAPPL_THEME", "hacker"),
                ("TESTAPPL_NESTED__LEVEL", "trace"),
            ])
            .locked(LOCKED)
            .load();
        assert_eq!(cfg.nested.keep, 5, "layer 1: default nobody touched");
        assert_eq!(cfg.font_size, 14, "layer 2: file beats default");
        assert_eq!(cfg.theme, "hacker", "layer 3: env beats file");
        assert_eq!(
            cfg.nested.level, "error",
            "layer 4: locked beats file and env"
        );
    }

    #[test]
    fn locked_is_per_leaf_and_leaves_siblings_settable() {
        // The fragment names `nested.level` only; `nested.keep` in the same
        // table must remain the user's to set.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "[nested]\nlevel = \"debug\"\nkeep = 99\n");
        let cfg: TestConfig = loader(&path).locked(LOCKED).load();
        assert_eq!(cfg.nested.level, "error", "locked leaf fixed");
        assert_eq!(cfg.nested.keep, 99, "sibling leaf still user-settable");
    }

    #[test]
    fn save_omits_locked_keys() {
        // The mandatory skip (`edf5a4` D): without it the first settings write
        // stamps the fixed value into the user's file and manufactures exactly
        // the trap the locked layer exists to prevent.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let cfg = TestConfig {
            theme: "midnight".into(),
            font_size: 13,
            nested: Nested {
                level: "error".into(),
                keep: 7,
            },
        };
        Loader::new("testapp")
            .path_override(&path)
            .locked(LOCKED)
            .save(&cfg)
            .unwrap();

        let written = std::fs::read_to_string(&path).unwrap();
        assert!(
            !written.contains("level"),
            "locked key was written to the user's file:\n{written}"
        );
        assert!(
            written.contains("keep"),
            "sibling key must still be written"
        );
        assert!(written.contains("midnight"), "unlocked keys still written");

        // And the locked value is still what a reload yields.
        let reloaded: TestConfig = Loader::new("testapp")
            .path_override(&path)
            .locked(LOCKED)
            .load();
        assert_eq!(reloaded.nested.level, "error");
        assert_eq!(reloaded.nested.keep, 7);
    }

    #[test]
    fn save_prunes_a_table_left_empty_by_the_skip() {
        // If every key of a table is locked, the skip must not leave a bare
        // `[section]` header behind in the user's file.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        Loader::new("testapp")
            .path_override(&path)
            .locked("[nested]\nlevel = \"error\"\nkeep = 1\n")
            .save(&TestConfig::default())
            .unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(
            !written.contains("nested"),
            "empty locked table left behind:\n{written}"
        );
        assert!(written.contains("theme"), "unlocked keys still written");
    }

    #[test]
    fn ignored_overrides_names_a_file_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "[nested]\nlevel = \"debug\"\n");
        let (cfg, report): (TestConfig, LoadReport) = loader(&path)
            .locked(LOCKED)
            .try_load_reported()
            .expect("load");
        assert_eq!(cfg.nested.level, "error");
        assert_eq!(report.ignored_overrides, vec!["nested.level".to_string()]);
    }

    #[test]
    fn ignored_overrides_names_an_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.toml");
        let (cfg, report): (TestConfig, LoadReport) = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("TESTAPPE")
            .env_vars([("TESTAPPE_NESTED__LEVEL", "trace")])
            .locked(LOCKED)
            .try_load_reported()
            .expect("load");
        assert_eq!(cfg.nested.level, "error");
        assert_eq!(report.ignored_overrides, vec!["nested.level".to_string()]);
    }

    #[test]
    fn ignored_overrides_is_empty_when_nobody_tried() {
        let dir = tempfile::tempdir().unwrap();
        // The user sets a *sibling* of the locked key, which is entirely legal.
        let path = write_file(&dir, "[nested]\nkeep = 3\n");
        let (_, report): (TestConfig, LoadReport) = loader(&path)
            .locked(LOCKED)
            .try_load_reported()
            .expect("load");
        assert!(
            report.ignored_overrides.is_empty(),
            "got {:?}",
            report.ignored_overrides
        );
    }

    #[test]
    fn try_load_reported_without_a_locked_layer_reports_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\n");
        let (cfg, report): (TestConfig, LoadReport) =
            loader(&path).try_load_reported().expect("load");
        assert_eq!(cfg.theme, "light");
        assert!(report.ignored_overrides.is_empty());
    }

    #[test]
    #[should_panic(expected = "locked fragment is not valid TOML")]
    fn malformed_locked_fragment_panics() {
        // The one ruled carve-out from SPEC-01 §1 (`edf5a4` D): a locked
        // fragment is the programmer's input, not the user's.
        let _ = Loader::new("testapp").locked("this is = = not valid toml\n");
    }

    #[test]
    fn locked_applies_with_no_file_and_no_env() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.toml");
        let cfg: TestConfig = loader(&path).locked(LOCKED).load();
        assert_eq!(cfg.nested.level, "error");
        assert_eq!(cfg.theme, "dark", "everything else still defaults");
    }

    // --- v0.3.0: the reload handle (`c38eec` A) ---

    /// Replace a config file in one step, so a concurrent reader/reloader can
    /// never catch it half-written. Only the concurrency test strictly needs
    /// this, but every reload test uses it so none of them can go flaky.
    fn rewrite(path: &Path, contents: &str) {
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, contents).expect("write temp");
        std::fs::rename(&tmp, path).expect("rename over config");
    }

    #[test]
    fn reload_picks_up_a_changed_file_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\n");
        let handle: Reloadable<TestConfig> = loader(&path).try_reloadable().expect("initial load");
        assert_eq!(handle.get().theme, "light");
        assert_eq!(handle.get().font_size, 12, "untouched key still defaults");

        rewrite(&path, "theme = \"midnight\"\nfont_size = 20\n");
        // Nothing changes until the consumer pulls the trigger — Ignition
        // watches no file and starts no thread.
        assert_eq!(handle.get().theme, "light", "no implicit reload");

        let fresh = handle.reload().expect("reload");
        assert_eq!(fresh.theme, "midnight");
        assert_eq!(handle.get().theme, "midnight", "the handle swapped too");
        assert_eq!(handle.get().font_size, 20);
    }

    #[test]
    fn reload_keeps_the_previous_value_when_the_new_file_is_malformed() {
        // The subtlest requirement in `c38eec`: this failure mode has no
        // analogue at startup. A daemon that reloads into a typo must keep
        // running on its last good config.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\nfont_size = 14\n");
        let handle: Reloadable<TestConfig> = loader(&path).try_reloadable().expect("initial load");

        rewrite(&path, "this is = = not valid toml\n");
        let err = handle.reload().unwrap_err();
        match err {
            ConfigError::Parse { path: p, .. } => assert_eq!(p, path),
            other => panic!("expected Parse, got {other:?}"),
        }
        assert_eq!(handle.get().theme, "light", "last good value kept");
        assert_eq!(handle.get().font_size, 14);

        // A schema mismatch (valid TOML, wrong type) is the same story.
        rewrite(&path, "font_size = \"enormous\"\n");
        assert!(matches!(
            handle.reload().unwrap_err(),
            ConfigError::Parse { .. }
        ));
        assert_eq!(handle.get().font_size, 14, "still the last good value");

        // And the handle recovers once the file is fixed.
        rewrite(&path, "theme = \"repaired\"\n");
        assert_eq!(handle.reload().expect("reload").theme, "repaired");
    }

    #[test]
    fn reload_reapplies_the_locked_layer() {
        // Trivial because the fragment is parsed once on the `Loader` — and
        // silently wrong if the reload path ever stops carrying that loader.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\n");
        let handle: Reloadable<TestConfig> = loader(&path)
            .locked(LOCKED)
            .try_reloadable()
            .expect("initial load");
        assert_eq!(handle.get().nested.level, "error");

        // The user now tries to move the locked key, and changes a legal one.
        rewrite(
            &path,
            "theme = \"midnight\"\n[nested]\nlevel = \"trace\"\nkeep = 9\n",
        );
        let (cfg, report) = handle.reload_reported().expect("reload");
        assert_eq!(cfg.theme, "midnight", "the legal change landed");
        assert_eq!(cfg.nested.keep, 9, "sibling of a locked leaf still theirs");
        assert_eq!(cfg.nested.level, "error", "locked survives the reload");
        assert_eq!(
            report.ignored_overrides,
            vec!["nested.level".to_string()],
            "and the ignored override is reported on the reload pass too"
        );
    }

    #[test]
    fn locked_still_beats_file_and_env_after_a_reload() {
        // Precedence is a property of the whole chain, not just of the first
        // load: all four layers must be re-resolved, in the same order.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "font_size = 14\n");
        let handle: Reloadable<TestConfig> = Loader::new("testapp")
            .path_override(&path)
            .env_prefix("TESTAPPR")
            .env_vars([
                ("TESTAPPR_THEME", "hacker"),
                ("TESTAPPR_NESTED__LEVEL", "trace"),
            ])
            .locked(LOCKED)
            .try_reloadable()
            .expect("initial load");

        rewrite(
            &path,
            "theme = \"light\"\nfont_size = 16\n[nested]\nlevel = \"debug\"\n",
        );
        let cfg = handle.reload().expect("reload");
        assert_eq!(cfg.nested.keep, 5, "layer 1: default nobody touched");
        assert_eq!(
            cfg.font_size, 16,
            "layer 2: the reloaded file beats default"
        );
        assert_eq!(cfg.theme, "hacker", "layer 3: env still beats file");
        assert_eq!(
            cfg.nested.level, "error",
            "layer 4: locked still beats file and env"
        );
    }

    #[test]
    fn cloned_handles_share_one_reloaded_value() {
        // Propagation is the point of option A: a value handed to five
        // components must not need five reloads.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\n");
        let a: Reloadable<TestConfig> = loader(&path).try_reloadable().expect("initial load");
        let b = a.clone();
        assert_eq!(b.get().theme, "light");

        rewrite(&path, "theme = \"midnight\"\n");
        a.reload().expect("reload");
        assert_eq!(b.get().theme, "midnight", "the clone observes the swap");

        // A snapshot taken before the reload is still whole and still readable.
        let snapshot = b.get();
        rewrite(&path, "theme = \"later\"\n");
        b.reload().expect("reload");
        assert_eq!(snapshot.theme, "midnight", "an held snapshot never changes");
        assert_eq!(a.get().theme, "later");
    }

    #[test]
    fn reloadable_degrades_to_defaults_like_load() {
        // The non-`try` constructor keeps SPEC-01 §1: a broken file at startup
        // yields a complete, usable value rather than refusing to start.
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "this is = = not valid toml\n");
        let handle: Reloadable<TestConfig> = loader(&path).reloadable();
        assert_eq!(*handle.get(), TestConfig::default());
        // And the loader is retained, so the same path is reloaded later.
        assert_eq!(handle.loader().config_path(), Some(path.clone()));
        rewrite(&path, "theme = \"fixed\"\n");
        assert_eq!(handle.reload().expect("reload").theme, "fixed");
    }

    #[test]
    fn reloadable_handle_is_send_and_sync() {
        // It is only useful if it can cross a thread boundary, which is what
        // "cheap, concurrent reads" means in practice.
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Reloadable<TestConfig>>();
    }

    #[test]
    fn concurrent_readers_never_observe_a_torn_value() {
        // Readers race a stream of reloads. Every value they see must be one
        // whole layered result — never one field from the old and one from the
        // new — which is what swapping an `Arc` under a write lock buys.
        use std::sync::atomic::{AtomicBool, Ordering};

        const PAIRS: [(&str, u8); 2] = [("light", 14), ("hacker", 20)];

        let dir = tempfile::tempdir().unwrap();
        let path = write_file(&dir, "theme = \"light\"\nfont_size = 14\n");
        let handle: Reloadable<TestConfig> = loader(&path).try_reloadable().expect("initial load");

        let stop = Arc::new(AtomicBool::new(false));
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let handle = handle.clone();
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    let mut reads = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        let cfg = handle.get();
                        assert!(
                            PAIRS
                                .iter()
                                .any(|(t, s)| cfg.theme == *t && cfg.font_size == *s),
                            "torn value: theme={} font_size={}",
                            cfg.theme,
                            cfg.font_size
                        );
                        reads += 1;
                    }
                    reads
                })
            })
            .collect();

        for i in 0..200_usize {
            let (theme, size) = PAIRS[i % PAIRS.len()];
            rewrite(&path, &format!("theme = \"{theme}\"\nfont_size = {size}\n"));
            handle.reload().expect("reload");
        }
        stop.store(true, Ordering::Relaxed);

        for reader in readers {
            let reads = reader.join().expect("reader thread saw a torn value");
            assert!(reads > 0, "reader never got to read");
        }
    }
}
