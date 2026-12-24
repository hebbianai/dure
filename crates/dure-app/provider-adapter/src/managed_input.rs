//! Provider input selected against the exact local runtime that will launch it.
use super::{PromptDelivery, adapter, failure};
use dure_app::{ExtensionFailureCodeV1, ProviderIdV1};
use hmux_runtime_contract::{
    MANAGED_CREATE_CAPABILITY, MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY,
    MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagedInput {
    Stdin,
    Instructions,
}

impl ManagedInput {
    pub fn for_provider(provider_id: &str) -> Option<Self> {
        let id = ProviderIdV1::new(provider_id).ok()?;
        match adapter(&id)?.prompt_delivery {
            PromptDelivery::StdinOrFramedPositional => Some(Self::Stdin),
            PromptDelivery::InstructionsOrText => Some(Self::Instructions),
            _ => None,
        }
    }

    /// Only a positive managed-create probe permits the argument fallback.
    pub fn negotiate(self, lists: impl Fn(&str) -> bool) -> Result<Option<Self>, &'static str> {
        if !lists(MANAGED_CREATE_CAPABILITY) {
            return Err("Missing managed create capability");
        }
        let capability = match self {
            Self::Stdin => MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY,
            Self::Instructions => MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY,
        };
        Ok(lists(capability).then_some(self))
    }

    /// Keep the PTY through setup. Only the stdin route redirects the provider.
    pub fn prepare(
        self,
        arguments: &mut Vec<String>,
    ) -> Result<&'static [&'static str], ExtensionFailureCodeV1> {
        match self {
            Self::Stdin => Ok(&[
                "/bin/sh",
                "-c",
                r#"exec "$@" <&3 3<&-"#,
                "dure-provider-stdin",
            ]),
            Self::Instructions => {
                *empty_text_slot(arguments)? = "--instructions".into();
                arguments.insert(3, "/dev/fd/3".into());
                Ok(&[])
            }
        }
    }
}

// Interactive runs require one input even for an empty launch. Replace only
// the reviewed placeholder, preserving model options and exact resume flags.
pub(super) fn empty_text_slot(
    arguments: &mut [String],
) -> Result<&mut String, ExtensionFailureCodeV1> {
    match arguments {
        [run, interactive, slot, ..]
            if run == "run" && interactive == "--interactive" && slot == "--text=" =>
        {
            Ok(slot)
        }
        _ => Err(failure("initial_prompt_launch_unsupported")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_and_stdin_are_independent_and_both_require_managed_create() {
        for (id, own, other) in [
            (
                "goose",
                MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY,
                MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY,
            ),
            (
                "openclaude",
                MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY,
                MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY,
            ),
        ] {
            let input = ManagedInput::for_provider(id).unwrap();
            assert!(input.negotiate(|name| name == own).is_err());
            assert_eq!(
                input.negotiate(|name| name == MANAGED_CREATE_CAPABILITY || name == other),
                Ok(None)
            );
            assert_eq!(
                input.negotiate(|name| name == MANAGED_CREATE_CAPABILITY || name == own),
                Ok(Some(input))
            );
        }
    }

    #[test]
    fn file_route_refuses_an_unreviewed_placeholder() {
        let mut arguments = vec![
            "run".into(),
            "--interactive".into(),
            "--text=existing".into(),
        ];
        assert!(ManagedInput::Instructions.prepare(&mut arguments).is_err());
        assert_eq!(arguments[2], "--text=existing");
    }
}
