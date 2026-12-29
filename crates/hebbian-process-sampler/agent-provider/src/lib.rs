//! Which coding-agent CLIs Dure recognises, and the id each one goes by.
//!
//! This is the one Rust definition. The process sampler detects these CLIs and
//! keys its permanent wire codes by this enum; `hmux-session-protocol`
//! re-exports it, so a detected agent reaches a frame without a mapping. The
//! id is the app's provider id (`cli/lib/contracts/provider-catalog.mjs`), and
//! it selects the logo and label in the UI, so ids never change.
//!
//! [`AgentProvider::opens_conversation`] reads one command line of a CLI:
//! whether it opens the conversation or runs one of the CLI's own commands.
//!
//! The crate is cross-platform and has no dependency besides serde, so the
//! protocol can link it on every client.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

mod invocation;

/// Declares the enum, its serde names, [`AgentProvider::ALL`],
/// [`AgentProvider::as_str`] and [`AgentProvider::programs`] from one table, so
/// each id and each program is written once.
macro_rules! agent_providers {
    ($($variant:ident => $id:literal, runs [$($program:literal),+],)+) => {
        /// A coding-agent CLI. It serializes as its id.
        #[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
        pub enum AgentProvider {
            $(
                #[serde(rename = $id)]
                $variant,
            )+
        }

        impl AgentProvider {
            /// Every provider, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The provider id, which is also its serde name.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)+
                }
            }

            /// The names of its executables, which are not those of its
            /// packages. `testdata/agent-executables-v1.json` of the sampler
            /// holds them and the app's provider catalog to the same list.
            #[must_use]
            pub const fn programs(self) -> &'static [&'static str] {
                match self {
                    $(Self::$variant => &[$($program),+],)+
                }
            }
        }
    };
}

agent_providers! {
    Claude => "claude", runs ["claude"],
    Codex => "codex", runs ["codex"],
    Kimi => "kimi", runs ["kimi", "kimi-code"],
    Gemini => "gemini", runs ["gemini"],
    Cursor => "cursor", runs ["cursor-agent"],
    Copilot => "copilot", runs ["copilot"],
    Opencode => "opencode", runs ["opencode"],
    Amp => "amp", runs ["amp"],
    Goose => "goose", runs ["goose"],
    Droid => "droid", runs ["droid"],
    Auggie => "auggie", runs ["auggie"],
    Grok => "grok", runs ["grok"],
    Hermes => "hermes", runs ["hermes"],
    QwenCode => "qwen-code", runs ["qwen"],
    Cline => "cline", runs ["cline"],
    Continue => "continue", runs ["cn"],
    Charm => "charm", runs ["crush"],
    Codebuff => "codebuff", runs ["codebuff"],
    Kilocode => "kilocode", runs ["kilo", "kilocode"],
    Kiro => "kiro", runs ["kiro", "kiro-cli"],
    RovoDev => "rovo-dev", runs ["acli"],
    MistralVibe => "mistral-vibe", runs ["vibe", "vibe-acp"],
    Antigravity => "antigravity", runs ["agy"],
    Openclaude => "openclaude", runs ["openclaude"],
    Pi => "pi", runs ["pi"],
    OhMyPi => "oh-my-pi", runs ["omp"],
    CommandCode => "command-code", runs ["cmd", "command-code"],
}

impl AgentProvider {
    /// The provider with exactly this id. Ids are case-sensitive.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|provider| provider.as_str() == id)
    }

    /// The argument that makes its program the agent, where the program also
    /// does other work: `acli jira …` is not Rovo Dev.
    #[must_use]
    pub const fn required_argument(self) -> Option<&'static str> {
        match self {
            Self::RovoDev => Some("rovodev"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AgentProvider;
    use std::collections::HashSet;

    #[test]
    fn every_id_is_unique_and_parses_back_to_its_provider() {
        let mut ids = HashSet::new();
        for provider in AgentProvider::ALL.iter().copied() {
            assert!(ids.insert(provider.as_str()), "{provider:?}");
            assert_eq!(AgentProvider::from_id(provider.as_str()), Some(provider));
        }
        assert_eq!(AgentProvider::from_id("CoDeX"), None);
        assert_eq!(AgentProvider::from_id("qwen_code"), None);
        assert_eq!(AgentProvider::from_id(""), None);
    }

    #[test]
    fn serde_name_is_the_id() {
        for provider in AgentProvider::ALL.iter().copied() {
            let encoded = serde_json::to_string(&provider).unwrap();
            assert_eq!(encoded, format!("\"{}\"", provider.as_str()));
            assert_eq!(
                serde_json::from_str::<AgentProvider>(&encoded).unwrap(),
                provider
            );
        }
        assert!(serde_json::from_str::<AgentProvider>("\"qwen_code\"").is_err());
    }
}
