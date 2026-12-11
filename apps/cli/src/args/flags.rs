//! Flag grammar shared by every command parser.
//!
//! A command declares the exact flags it accepts. Scanning checks that declaration
//! before consuming a value, so an unknown flag fails as one flag rather than
//! swallowing the next token. `--json` and `--help`/`-h` are accepted everywhere.

use std::collections::{BTreeMap, BTreeSet};

use crate::CliError;

use super::Scanner;

/// One flag a command accepts and whether it consumes the following token as a value.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FlagDef {
    pub(crate) name: &'static str,
    pub(crate) takes_value: bool,
}

/// A flag that takes a value.
pub(crate) const fn flag(name: &'static str) -> FlagDef {
    FlagDef {
        name,
        takes_value: true,
    }
}

/// A boolean switch that takes no value.
pub(crate) const fn switch(name: &'static str) -> FlagDef {
    FlagDef {
        name,
        takes_value: false,
    }
}

/// The flags and positionals scanned for one command.
#[derive(Default)]
pub(crate) struct RawArgs {
    positionals: Vec<String>,
    bools: BTreeSet<String>,
    values: BTreeMap<String, Vec<String>>,
}

impl RawArgs {
    /// Scan every remaining token against this command's accepted flags.
    ///
    /// A token in flag position is matched against `allowed` before any value is
    /// taken, so an unknown flag never consumes the token that follows it. A known
    /// value flag takes the next token verbatim, even when it starts with `--`.
    pub(crate) fn parse(
        scanner: &mut Scanner,
        command: &str,
        allowed: &[FlagDef],
    ) -> Result<Self, CliError> {
        let mut raw = Self::default();
        while let Some(token) = scanner.take_token() {
            match token.as_str() {
                // Global flags are recognized here because this loop only sees tokens in
                // flag or positional position; a flag's value never reaches it.
                "--json" => scanner.json = true,
                "--help" | "-h" => scanner.help = true,
                _ if token.starts_with("--") => {
                    let Some(definition) = allowed.iter().find(|def| def.name == token) else {
                        return Err(unknown_flag(&token, command, allowed));
                    };
                    if definition.takes_value {
                        let value = scanner.value(&token)?;
                        raw.values.entry(token).or_default().push(value);
                    } else {
                        raw.bools.insert(token);
                    }
                }
                _ => raw.positionals.push(token),
            }
        }
        Ok(raw)
    }

    pub(crate) fn positional(&mut self, usage: &str) -> Result<String, CliError> {
        if self.positionals.is_empty() {
            return Err(CliError::Usage(format!("missing argument for {usage}")));
        }
        Ok(self.positionals.remove(0))
    }

    pub(crate) fn optional_positional(&mut self) -> Option<String> {
        if self.positionals.is_empty() {
            None
        } else {
            Some(self.positionals.remove(0))
        }
    }

    /// Take every remaining positional in the order it was given.
    pub(crate) fn positionals(&mut self) -> Vec<String> {
        std::mem::take(&mut self.positionals)
    }

    pub(crate) fn single(&mut self, flag: &str) -> Result<Option<String>, CliError> {
        let Some(mut values) = self.values.remove(flag) else {
            return Ok(None);
        };
        if values.len() != 1 {
            return Err(CliError::Usage(format!("{flag} may only be given once")));
        }
        Ok(values.pop())
    }

    pub(crate) fn required(&mut self, flag: &str) -> Result<String, CliError> {
        self.single(flag)?
            .ok_or_else(|| CliError::Usage(format!("missing required {flag}")))
    }

    pub(crate) fn list(&mut self, flag: &str) -> Vec<String> {
        self.values.remove(flag).unwrap_or_default()
    }

    pub(crate) fn present(&self, flag: &str) -> bool {
        self.values.contains_key(flag)
    }

    /// Consume a value-less flag, reporting whether it was present.
    pub(crate) fn flag(&mut self, flag: &str) -> bool {
        self.bools.remove(flag)
    }

    pub(crate) fn boolean(&mut self, flag: &str) -> Result<Option<bool>, CliError> {
        match self.single(flag)? {
            None => Ok(None),
            Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(Some(true)),
                "false" | "0" | "no" | "off" => Ok(Some(false)),
                _ => Err(CliError::Usage(format!(
                    "{flag} expects true or false, got {raw:?}"
                ))),
            },
        }
    }

    pub(crate) fn number<T: std::str::FromStr>(
        &mut self,
        flag: &str,
    ) -> Result<Option<T>, CliError> {
        self.single(flag)?
            .map(|raw| {
                raw.parse()
                    .map_err(|_| CliError::Usage(format!("{flag} expects a number, got {raw:?}")))
            })
            .transpose()
    }

    pub(crate) fn finish(&self, command: &str) -> Result<(), CliError> {
        let extra = self
            .positionals
            .first()
            .or_else(|| self.values.keys().next())
            .or_else(|| self.bools.iter().next());
        match extra {
            Some(extra) => Err(CliError::Usage(format!(
                "unexpected argument {extra:?} for {command}"
            ))),
            None => Ok(()),
        }
    }
}

/// Build the error for a flag the command does not accept.
fn unknown_flag(raw: &str, command: &str, allowed: &[FlagDef]) -> CliError {
    if command == "pair" && (raw == "--code" || raw.starts_with("--code=")) {
        return CliError::Usage(
            "pair reads the enrollment code from stdin, not --code".to_string(),
        );
    }
    if raw == "--local" {
        return CliError::Usage(
            "`--local` is only valid for Hub Local Root operations: list devices, create or \
             rotate webtoken, approve or deny device:<request-id>, revoke credential:<id>, \
             and revoke --all"
                .to_string(),
        );
    }
    let mut message = format!("unknown flag {raw:?} for {command}");
    if let Some(hint) = suggest(raw, allowed.iter().map(|def| def.name)) {
        message.push_str(&format!("\nhint: did you mean {hint:?}?"));
    }
    message.push_str(&format!(
        "\nrun `myrlet {command} --help` for the accepted flags"
    ));
    CliError::Usage(message)
}

/// The closest known name, when one is close enough to be a plausible typo.
///
/// Dashes and command separators are ignored so `task` suggests `tasks` and
/// `--stat` suggests `--status`.
pub(crate) fn suggest<'a>(
    raw: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let raw = raw.trim_start_matches('-');
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        let stripped = candidate.trim_start_matches('-');
        let distance = edit_distance(raw, stripped);
        let close = distance <= 2 || stripped.starts_with(raw) || raw.starts_with(stripped);
        if !close {
            continue;
        }
        let better = match best {
            None => true,
            Some((best_distance, _)) => distance < best_distance,
        };
        if better {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Levenshtein distance between two names, used only for did-you-mean hints.
fn edit_distance(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];
    for (left_index, left_char) in left.chars().enumerate() {
        current[0] = left_index + 1;
        for (right_index, right_char) in right.iter().enumerate() {
            let cost = usize::from(left_char != *right_char);
            current[right_index + 1] = (previous[right_index] + cost)
                .min(previous[right_index + 1] + 1)
                .min(current[right_index] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}
