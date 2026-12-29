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

    /// The desktop requests an interactive session before it knows whether
    /// a launch has a first turn. Preserve the exact identity and options.
    pub fn catalog_arguments(
        self,
        arguments: &mut Vec<String>,
    ) -> Result<(), ExtensionFailureCodeV1> {
        if self == Self::Instructions {
            let prefix = goose_input_prefix(arguments)?;
            if prefix != 1 {
                arguments.splice(..prefix, ["session".into()]);
            }
        }
        Ok(())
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
                prepare_run(arguments, ["--instructions".into(), "/dev/fd/3".into()])?;
                Ok(&[])
            }
        }
    }
}

// An empty --text= still sends a turn. Switch from session to run only
// when a real first message is ready, keeping model and resume arguments.
pub(super) fn prepare_run(
    arguments: &mut Vec<String>,
    input: impl IntoIterator<Item = String>,
) -> Result<(), ExtensionFailureCodeV1> {
    let prefix = goose_input_prefix(arguments)?;
    arguments.splice(
        ..prefix,
        ["run".into(), "--interactive".into()]
            .into_iter()
            .chain(input),
    );
    Ok(())
}

fn goose_input_prefix(arguments: &[String]) -> Result<usize, ExtensionFailureCodeV1> {
    match arguments {
        [cmd, ..] if cmd == "session" => Ok(1),
        // Accept plans prepared by older hosts, but never replace a real brief.
        [cmd, interactive, slot, ..]
            if cmd == "run" && interactive == "--interactive" && slot == "--text=" =>
        {
            Ok(3)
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
            let input = ManagedInput::for_provider(id);
            if crate::provider_shutdown_message(id).is_some() {
                assert_eq!(input, None);
                continue;
            }
            let input = input.unwrap();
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
    fn catalog_and_instructions_keep_the_same_requested_conversation() {
        use crate::{NativeProviderConversationReference, native_provider_launch_plan};
        use dure_app::ProviderPermissionModeV1;
        let provider = ProviderIdV1::new("goose").unwrap();
        if crate::provider_shutdown_message(provider.as_str()).is_some() {
            assert_eq!(ManagedInput::for_provider(provider.as_str()), None);
            return;
        }
        let input = ManagedInput::for_provider(provider.as_str()).unwrap();
        let mut args = native_provider_launch_plan(
            &provider,
            &ProviderPermissionModeV1::Default,
            None,
            None,
            NativeProviderConversationReference::Exact("thread-42"),
        )
        .unwrap()
        .unwrap()
        .arguments;
        let mut catalog = args.clone();
        input.catalog_arguments(&mut catalog).unwrap();
        assert_eq!(
            catalog,
            ["session", "--resume", "--session-id", "thread-42"]
        );
        assert!(input.prepare(&mut args).unwrap().is_empty());
        assert_eq!(
            args,
            [
                "run",
                "--interactive",
                "--instructions",
                "/dev/fd/3",
                "--resume",
                "--session-id",
                "thread-42"
            ]
        );
    }

    #[test]
    fn an_older_hosts_empty_text_slot_still_accepts_private_input() {
        let mut arguments = ["run", "--interactive", "--text=", "--model", "fixture"]
            .map(String::from)
            .to_vec();
        let mut catalog = arguments.clone();
        ManagedInput::Instructions
            .catalog_arguments(&mut catalog)
            .unwrap();
        assert_eq!(catalog, ["session", "--model", "fixture"]);
        ManagedInput::Instructions.prepare(&mut arguments).unwrap();
        assert_eq!(
            arguments,
            [
                "run",
                "--interactive",
                "--instructions",
                "/dev/fd/3",
                "--model",
                "fixture"
            ]
        );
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
