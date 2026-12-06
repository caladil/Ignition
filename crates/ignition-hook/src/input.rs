//! The hook's arguments document, and the old variables a runner may set
//! beside it.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{HookError, one_line};

/// The version of the documents this build reads and writes. Another is
/// refused.
pub const CONTRACT: u32 = 1;

/// The environment variable holding the absolute path of the run's
/// `input.json`. The only one a hook needs.
pub const INPUT_ENV: &str = "IGNITION_HOOK_INPUT";

const RUN_MAX: usize = 64;
const NAME_MAX: usize = 64;
const LABEL_MAX: usize = 80;
const AGENT_MAX: usize = 120;
const REASON_MAX: usize = 200;

/// What a hook receives: one JSON document, `input.json`, in its run folder.
/// An unknown field is refused, and [`Input::check`] holds every value to its
/// rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Input {
    /// The document's version, [`CONTRACT`].
    pub contract: u32,
    /// The run's id, as the host names it: one line of 1 to 64 characters.
    pub run: String,
    /// The hook's name: lowercase letters, digits and hyphens, 1 to 64, not
    /// starting with a hyphen.
    pub hook: String,
    /// The hook's button words: one line of at most 80 characters.
    pub label: String,
    /// What it does, in plain words read before it runs: not empty.
    pub says: String,
    /// Who asked for the run: one line of at most 120 characters.
    pub agent: String,
    /// Why, in one line of at most 200 characters, if the asker said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The absolute folder the script starts in. Without one it starts in the
    /// run folder; one that doesn't exist when the run starts is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The hook's arguments, each name lowercase letters, digits and
    /// underscores (1 to 64, starting with a letter), each value any string
    /// without a NUL.
    #[serde(default)]
    pub args: BTreeMap<String, String>,
    /// The absolute path the hook writes its result to. The run folder sets
    /// it ([`crate::RunFolder::prepare`]).
    pub result: String,
    /// The host's own executable, absolute, for a hook that calls back into
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    /// What the hook's last run handed back as its state, if the host keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<serde_json::Map<String, serde_json::Value>>,
}

crate::map_only!(Input, "an arguments document");

impl Input {
    /// A document with the required fields and nothing optional; the run
    /// folder fills in `result`.
    #[must_use]
    pub fn new(run: &str, hook: &str, label: &str, says: &str, agent: &str) -> Self {
        Self {
            contract: CONTRACT,
            run: run.into(),
            hook: hook.into(),
            label: label.into(),
            says: says.into(),
            agent: agent.into(),
            reason: None,
            folder: None,
            args: BTreeMap::new(),
            result: String::new(),
            exe: None,
            state: None,
        }
    }

    /// Read a document (a leading byte-order mark skipped) and check it.
    ///
    /// # Errors
    /// [`HookError::Invalid`]: not JSON, an unknown or missing field, or a
    /// value [`Input::check`] refuses.
    pub fn parse(text: &str) -> Result<Self, HookError> {
        let input: Self =
            serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
                HookError::Invalid(format!("the hook's arguments document isn't valid: {e}"))
            })?;
        input.check()?;
        Ok(input)
    }

    /// The document as pretty-printed JSON.
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Hold every field to its rule.
    ///
    /// # Errors
    /// [`HookError::Invalid`], naming the first field that breaks its rule.
    pub fn check(&self) -> Result<(), HookError> {
        let refuse = |why: String| Err(HookError::Invalid(why));
        if self.contract != CONTRACT {
            return refuse(format!(
                "`contract` is {CONTRACT}, the version this build reads; the document says {}.",
                self.contract
            ));
        }
        if !one_line(&self.run, RUN_MAX) {
            return refuse(format!(
                "`run` is the run's id: one line of 1 to {RUN_MAX} characters; {:?} isn't one.",
                self.run
            ));
        }
        if !hook_name(&self.hook) {
            return refuse(format!(
                "`hook` is lowercase letters, digits and hyphens, 1 to {NAME_MAX}, not starting with a hyphen; {:?} isn't one.",
                self.hook
            ));
        }
        if !one_line(&self.label, LABEL_MAX) {
            return refuse(format!(
                "`label` is one line of 1 to {LABEL_MAX} characters."
            ));
        }
        if self.says.trim().is_empty() || self.says.contains('\0') {
            return refuse(
                "`says` is what the hook does, in plain words; it can't be empty.".into(),
            );
        }
        if !one_line(&self.agent, AGENT_MAX) {
            return refuse(format!(
                "`agent` is who asked: one line of 1 to {AGENT_MAX} characters."
            ));
        }
        if let Some(r) = &self.reason
            && !one_line(r, REASON_MAX)
        {
            return refuse(format!(
                "`reason` is one line of 1 to {REASON_MAX} characters, or left out."
            ));
        }
        for (field, value) in [("folder", &self.folder), ("exe", &self.exe)] {
            if let Some(v) = value
                && !absolute(v)
            {
                return refuse(format!(
                    "`{field}` is an absolute path, or left out; {v:?} isn't one."
                ));
            }
        }
        if !absolute(&self.result) {
            return refuse(format!(
                "`result` is the absolute path the hook writes its result to; {:?} isn't one.",
                self.result
            ));
        }
        for (name, value) in &self.args {
            if !arg_name(name) {
                return refuse(format!(
                    "`args` names are lowercase letters, digits and underscores, 1 to {NAME_MAX}, starting with a letter; {name:?} isn't one."
                ));
            }
            if value.contains('\0') {
                return refuse(format!(
                    "`args.{name}` holds a NUL, which no environment or command line can carry."
                ));
            }
        }
        Ok(())
    }
}

fn hook_name(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= NAME_MAX
        && !v.starts_with('-')
        && v.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn arg_name(v: &str) -> bool {
    v.len() <= NAME_MAX
        && v.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && v.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn absolute(v: &str) -> bool {
    !v.is_empty() && !v.contains('\0') && Path::new(v).is_absolute()
}

/// The variables a runner sets beside [`INPUT_ENV`] for scripts written
/// before the arguments document, under a prefix of the host's choosing.
/// With the prefix `P`:
///
/// | Variable | Holds |
/// | :-- | :-- |
/// | `P_RESULT` | `result` |
/// | `P_ITEM` | `run` (the name the first hook runner gave the run's id) |
/// | `P_AGENT` | `agent` |
/// | `P_PROJECT` | `folder` |
/// | `P_EXE` | `exe` |
/// | `P_REASON` | `reason` |
/// | `P_ARG_<NAME>` | each argument, its name in capitals |
///
/// One whose field is absent is removed from the run's environment rather
/// than inherited from the host's, and so is every inherited `P_ARG_*`: a
/// script sees exactly the run's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyEnv {
    prefix: String,
}

impl LegacyEnv {
    /// A prefix of capitals, digits and underscores, starting with a capital.
    ///
    /// # Errors
    /// [`HookError::Invalid`]: not such a prefix, or `IGNITION_HOOK`, whose
    /// variables would collide with [`INPUT_ENV`].
    pub fn new(prefix: &str) -> Result<Self, HookError> {
        let shaped = prefix
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
            && prefix
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !shaped || prefix == "IGNITION_HOOK" {
            return Err(HookError::Invalid(format!(
                "a legacy variables' prefix is capitals, digits and underscores, starting with a capital, and not IGNITION_HOOK; {prefix:?} isn't one."
            )));
        }
        Ok(Self {
            prefix: prefix.into(),
        })
    }

    /// The prefix, without its underscore.
    #[must_use]
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// The prefix of the argument variables: `P_ARG_`.
    #[must_use]
    pub fn arg_prefix(&self) -> String {
        format!("{}_ARG_", self.prefix)
    }

    /// The variables to set for `input`, in a fixed order: the result, the
    /// run, the agent, then the folder, the executable and the reason when
    /// given, then each argument by name.
    #[must_use]
    pub fn vars(&self, input: &Input) -> Vec<(String, String)> {
        let p = &self.prefix;
        let mut out = vec![
            (format!("{p}_RESULT"), input.result.clone()),
            (format!("{p}_ITEM"), input.run.clone()),
            (format!("{p}_AGENT"), input.agent.clone()),
        ];
        for (name, value) in [
            ("PROJECT", &input.folder),
            ("EXE", &input.exe),
            ("REASON", &input.reason),
        ] {
            if let Some(v) = value {
                out.push((format!("{p}_{name}"), v.clone()));
            }
        }
        out.extend(input.args.iter().map(|(k, v)| {
            (
                format!("{}{}", self.arg_prefix(), k.to_ascii_uppercase()),
                v.clone(),
            )
        }));
        out
    }

    /// The variables to remove for `input`: those whose field is absent.
    #[must_use]
    pub fn unset(&self, input: &Input) -> Vec<String> {
        [
            ("PROJECT", input.folder.is_none()),
            ("EXE", input.exe.is_none()),
            ("REASON", input.reason.is_none()),
        ]
        .into_iter()
        .filter(|(_, absent)| *absent)
        .map(|(name, _)| format!("{}_{name}", self.prefix))
        .collect()
    }
}
