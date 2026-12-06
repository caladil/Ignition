//! The portable part of a hook runner (ADR-004 §3.5). A hook is a PowerShell 7
//! script a program runs for a person, out of process, where they can watch
//! it: a chore with a name, its arguments, and a result it hands back. This
//! crate is the part of running one that is the same on Windows, Linux and
//! macOS. Mechanism only: it names no program, and every label, wording and
//! window is the caller's. Written test first; see `tests/`.
//!
//! **A run** lives in a folder of its own, [`RunFolder`]:
//! - the run script, from [`compose`] or [`Script`]: a header that stops on
//!   errors and imports the PowerShell module `Ignition.Hooks` ([`Module`]),
//!   with the host's words for what to do when it won't load, then the host's
//!   own PowerShell library if it has one, then the hook itself ([`Body`]);
//! - `input.json`, the hook's arguments document ([`Input`]), whose path the
//!   script finds in [`INPUT_ENV`]; one document in place of a spray of
//!   environment variables. A runner may also set the old variables, under a
//!   prefix of its choosing ([`LegacyEnv`]), for scripts written before it;
//! - `run.json`, what to run and the host's own extras ([`RunFile`]);
//! - what the run leaves: `pid.txt`, `stopped`, `declined`, `output.log`,
//!   `result.json` ([`HookResult`], read as [`ResultRead`]) and `exit.json`
//!   ([`ExitFile`]), written last.
//!
//! **Launching** is [`run`] (the script alone, the exit code returned) or
//! [`execute`] (read the folder, run, write `exit.json`: never fails, every
//! refusal becomes a result and an exit code). [`Launch`] says how: which
//! `pwsh`, where output goes ([`Output`]), extra variables and standard
//! input (bytes, or the runner's own for a hook a person types into), and a
//! seam ([`Launch::configure`]) for what only the host knows,
//! such as starting with no console window. A terminal tab, a window of the
//! host's own, or an administrator prompt start the host's helper, never this
//! crate: the folder's `pid.txt`, `stopped` and `declined` are how they report
//! back, and [`RunFolder::poll`] reads them.
//!
//! **Refused, never guessed:** a document with an unknown field, a value
//! outside its rules or a contract this build doesn't know is refused with
//! the field named ([`HookError::Invalid`]). A result file that isn't valid is
//! reported as [`ResultRead::Invalid`], so a host keeps the exit code and says
//! why.
//!
//! **One schema:** [`SCHEMA`] is the JSON Schema of every document here, and
//! the `conformance` feature runs sample hooks through the runner under real
//! `pwsh` and checks what they leave against it ([`conformance`]).

mod folder;
mod input;
mod launch;
mod module;
mod result;
mod script;

#[cfg(feature = "conformance")]
pub mod conformance;

pub use folder::{Ended, Plan, Poll, Prepared, Run, RunFile, RunFolder, StopReason};
pub use input::{CONTRACT, INPUT_ENV, Input, LegacyEnv};
pub use launch::{EXIT_NO_MODULE, EXIT_NO_PWSH, EXIT_REFUSED, Launch, Output, Ran, execute, run};
pub use module::{
    MODULE_MANIFEST, MODULE_NAME, MODULE_SCRIPT, MODULE_VERSION, install_module, user_module_root,
};
pub use result::{
    ExitFile, FOLLOW_UP_MAX, HookResult, ResultRead, TEXT_MAX, THEN_ASKS_OPTIONS_MAX, TITLE_MAX,
    ThenAsks, ThenAsksError, cut_text,
};
pub use script::{Body, Module, Script, compose};

/// The JSON Schema (draft 2020-12) of every document a run reads or writes:
/// `$defs/input`, `$defs/run`, `$defs/result`, `$defs/then_asks` and
/// `$defs/exit`.
pub const SCHEMA: &str = include_str!("../schema/hook.schema.json");

/// Everything refused or failed.
#[derive(Debug, thiserror::Error)]
pub enum HookError {
    /// A document, a name or an argument that isn't valid, saying which field
    /// and why.
    #[error("{0}")]
    Invalid(String),
    /// A file or folder couldn't be read or written.
    #[error("couldn't {doing}: {source}")]
    Io {
        /// What was being done, as a phrase: "write the run file".
        doing: String,
        #[source]
        source: std::io::Error,
    },
    /// PowerShell 7 couldn't be started.
    #[error("couldn't start PowerShell 7 ({pwsh}): {source}")]
    NoPwsh {
        /// The program that was tried.
        pwsh: String,
        #[source]
        source: std::io::Error,
    },
}

impl HookError {
    pub(crate) fn io(doing: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            doing: doing.into(),
            source,
        }
    }
}

/// Every document here is a JSON object. serde's derive also reads a struct
/// from an array, field by field in order (`[]` would be an empty result, and
/// `[0]` an exit file), so each type is read through this instead: its derived
/// code made inherent with `#[serde(remote = "Self")]`, and the trait
/// implementations, written here, accepting a map and nothing else.
pub(crate) trait FromMap: Sized {
    /// What the document is, for the refusal.
    const WHAT: &'static str;
    fn from_map<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error>;
}

pub(crate) struct MapOnly<T>(std::marker::PhantomData<T>);

impl<'de, T: FromMap> serde::de::Visitor<'de> for MapOnly<T> {
    type Value = T;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}, as an object", T::WHAT)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::from_map(serde::de::value::MapAccessDeserializer::new(map))
    }
}

/// The trait implementations for a type derived with `#[serde(remote =
/// "Self")]`: serialized as derived, deserialized from a map only.
macro_rules! map_only {
    ($t:ty, $what:expr) => {
        impl $crate::FromMap for $t {
            const WHAT: &'static str = $what;
            fn from_map<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                <$t>::deserialize(d)
            }
        }
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                d.deserialize_map($crate::MapOnly::<$t>(std::marker::PhantomData))
            }
        }
        impl serde::Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                <$t>::serialize(self, s)
            }
        }
    };
}
pub(crate) use map_only;

/// Whether `v` is one line: not blank, at most `max` characters, and no
/// control characters.
pub(crate) fn one_line(v: &str, max: usize) -> bool {
    !v.trim().is_empty() && v.chars().count() <= max && !v.chars().any(char::is_control)
}
