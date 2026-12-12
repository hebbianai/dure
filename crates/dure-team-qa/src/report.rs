//! What a scenario found: one line per rule it checked.

use std::fmt;

/// One rule of the contract, and whether the host under test kept it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// The rule, as a sentence that is true when it holds.
    pub rule: String,
    /// `None` when it held; what was seen instead when it did not.
    pub broken: Option<String>,
}

/// Every check of one scenario run, in the order they ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub scenario: &'static str,
    pub checks: Vec<Check>,
}

impl Report {
    #[must_use]
    pub fn new(scenario: &'static str) -> Self {
        Self {
            scenario,
            checks: Vec::new(),
        }
    }

    /// Record `rule`: it held when `seen` is `Ok`, and `seen`'s error says
    /// what came instead.
    pub fn check(&mut self, rule: impl Into<String>, seen: Result<(), String>) {
        self.checks.push(Check {
            rule: rule.into(),
            broken: seen.err(),
        });
    }

    /// Whether every rule held.
    #[must_use]
    pub fn held(&self) -> bool {
        self.checks.iter().all(|check| check.broken.is_none())
    }

    /// The rules that did not hold.
    pub fn broken(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|check| check.broken.is_some())
    }

    /// Whether the rule named `rule` was checked and did not hold.
    #[must_use]
    pub fn broke(&self, rule: &str) -> bool {
        self.broken().any(|check| check.rule == rule)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "{}", self.scenario)?;
        for check in &self.checks {
            match &check.broken {
                None => writeln!(formatter, "  held    {}", check.rule)?,
                Some(seen) => writeln!(formatter, "  BROKEN  {}: {seen}", check.rule)?,
            }
        }
        Ok(())
    }
}
