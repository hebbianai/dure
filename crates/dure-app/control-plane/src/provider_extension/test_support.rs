use super::*;

pub(crate) fn test_provider_runtime_integrations(
    channel: &str,
    control_dir: PathBuf,
) -> Arc<dyn ProviderRuntimeIntegrationSource> {
    Arc::new(ChannelProviderRuntimeIntegrationSource::at(
        channel,
        control_dir,
    ))
}

/// The stable integrations of a backend that started in `home` with a Codex
/// config it can't use.
pub(crate) fn test_left_out_integrations(
    home: PathBuf,
    codex_home: PathBuf,
) -> Arc<dyn ProviderRuntimeIntegrationSource> {
    dure_private_files::create_private_directory(&home).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "notify = \"one string\"\n").unwrap();
    let mut source = ChannelProviderRuntimeIntegrationSource::at(STABLE_CHANNEL, home);
    let mut left_out = LeftOutProviders::new();
    backend_integration::publish_at(
        &source,
        Path::new("/fixture/dure-control-plane"),
        Path::new("/fixture/hmux-runtime"),
        Ok(codex_home),
        &mut left_out,
    )
    .unwrap();
    source.left_out = left_out;
    Arc::new(source)
}

#[derive(Clone)]
pub(crate) struct StaticProviderRuntimeIntegrationSource {
    pub(crate) integrations: BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>,
}

impl ProviderRuntimeIntegrationSource for StaticProviderRuntimeIntegrationSource {
    fn integration(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        self.integrations
            .get(provider_id)
            .cloned()
            .ok_or_else(integration_unavailable)
    }
}

/// What an app publishes for Codex: `elsewhere`, and on Windows its driver.
pub(crate) fn test_codex_integration(
    elsewhere: ProviderRuntimeIntegrationV1,
) -> ProviderRuntimeIntegrationV1 {
    if !cfg!(windows) {
        return elsewhere;
    }
    ProviderRuntimeIntegrationV1::SettingsFile {
        path: r"C:\fixture\managed-codex-driver.json".into(),
    }
}

pub(crate) fn test_integration_source() -> Arc<dyn ProviderRuntimeIntegrationSource> {
    Arc::new(StaticProviderRuntimeIntegrationSource {
        integrations: BTreeMap::from([
            (
                ProviderIdV1::new("codex").unwrap(),
                test_codex_integration(ProviderRuntimeIntegrationV1::NotificationCommand {
                    command: vec!["/fixture/managed-codex-notify.sh".into()],
                }),
            ),
            (
                ProviderIdV1::new("claude").unwrap(),
                ProviderRuntimeIntegrationV1::SettingsFile {
                    path: "/fixture/managed-claude-settings.json".into(),
                },
            ),
            (
                ProviderIdV1::new("pi").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-pi-launch.sh".into(),
                },
            ),
            (
                ProviderIdV1::new("gemini").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-gemini-launch.sh".into(),
                },
            ),
            (
                ProviderIdV1::new("qwen-code").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-qwen-launch.sh".into(),
                },
            ),
            (
                ProviderIdV1::new("openclaude").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-openclaude-launch.sh".into(),
                },
            ),
            // Only its launcher moves a launch onto a Dure account.
            (
                ProviderIdV1::new("antigravity").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-antigravity-launch.sh".into(),
                },
            ),
        ]),
    })
}

/// A host whose Chat runtimes serve exactly `providers`.
pub(crate) fn test_structured_sessions<'a>(
    providers: impl IntoIterator<Item = &'a str>,
) -> Arc<dyn StructuredSessionSource> {
    Arc::new(
        providers
            .into_iter()
            .map(|provider| ProviderIdV1::new(provider).unwrap())
            .collect::<std::collections::BTreeSet<_>>(),
    )
}

pub(crate) fn test_local_agent_provider_registry() -> AgentProviderRegistry {
    test_local_agent_provider_registry_with_chat(&["claude"])
}

/// The local providers, with new Chat sessions on `chat` alone.
pub(crate) fn test_local_agent_provider_registry_with_chat(chat: &[&str]) -> AgentProviderRegistry {
    provider_registry(
        test_integration_source(),
        test_structured_sessions(chat.iter().copied()),
    )
}

pub(crate) fn test_codex_provider_arguments(
    permission_mode: ProviderPermissionModeV1,
) -> Vec<String> {
    test_local_agent_provider_registry()
        .launch_plan(
            &ProviderIdV1::new("codex").unwrap(),
            &permission_mode,
            None,
            None,
            None,
        )
        .unwrap()
        .unwrap()
        .arguments
}

/// A host where no Dure app has published provider integrations, as on a
/// headless backend. Codex keeps its structured runtime.
pub(crate) fn test_unintegrated_provider_registry() -> AgentProviderRegistry {
    provider_registry(
        Arc::new(StaticProviderRuntimeIntegrationSource {
            integrations: BTreeMap::new(),
        }),
        test_structured_sessions(["codex"]),
    )
}

pub(crate) fn test_codex_structured_agent_provider_registry() -> AgentProviderRegistry {
    provider_registry(
        test_integration_source(),
        test_structured_sessions(["codex"]),
    )
}

/// An installed app binds its launch channel around the provider integration.
pub(crate) fn test_installed_provider_registry(
    provider: &str,
    executable: &str,
    integration: ProviderRuntimeIntegrationV1,
) -> AgentProviderRegistry {
    test_integrated_provider_registry(provider, executable, integration, Some(STABLE_CHANNEL))
}

/// One bundled provider with this integration, bound to `channel` if any.
pub(crate) fn test_integrated_provider_registry(
    provider: &str,
    executable: &str,
    integration: ProviderRuntimeIntegrationV1,
    channel: Option<&'static str>,
) -> AgentProviderRegistry {
    struct Installed(ProviderRuntimeIntegrationV1, Option<&'static str>);
    impl ProviderRuntimeIntegrationSource for Installed {
        fn app_channel(&self) -> Option<&str> {
            self.1
        }
        fn integration(
            &self,
            _: &ProviderIdV1,
        ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
            Ok(self.0.clone())
        }
    }
    let mut registry = AgentProviderRegistry::default();
    register_provider(
        &mut registry,
        BundledAgentProvider::new(
            "dure.test.installed",
            "Dure installed test provider",
            provider,
            executable,
            Arc::new(Installed(integration, channel)),
            test_structured_sessions([]),
        ),
    );
    registry
}

pub(crate) fn test_agent_provider_registry(executable: &str) -> AgentProviderRegistry {
    test_bundled_provider_registry("codex", executable, false)
}

pub(crate) fn test_structured_agent_provider_registry(provider: &str) -> AgentProviderRegistry {
    test_bundled_provider_registry(provider, provider, true)
}

pub(crate) fn test_bundled_provider_registry(
    provider: &str,
    executable: &str,
    structured: bool,
) -> AgentProviderRegistry {
    test_provider_registry(provider, executable, structured, test_integration_source())
}

pub(crate) fn test_bundled_providers_registry(
    providers: &[&str],
    executable: &str,
) -> AgentProviderRegistry {
    let source = test_integration_source();
    let structured_sessions = test_structured_sessions([]);
    let mut registry = AgentProviderRegistry::default();
    for provider in providers {
        register_provider(
            &mut registry,
            BundledAgentProvider::new(
                &format!("dure.test.{provider}"),
                &format!("Dure test {provider} provider"),
                provider,
                executable,
                Arc::clone(&source),
                Arc::clone(&structured_sessions),
            ),
        );
    }
    registry
}

/// One whose sessions start through Dure's launcher, here `executable` itself.
pub(crate) fn test_launcher_provider_registry(
    provider: &str,
    executable: &str,
) -> AgentProviderRegistry {
    let launcher = ProviderRuntimeIntegrationV1::CommandWrapper {
        path: executable.into(),
    };
    let source = Arc::new(StaticProviderRuntimeIntegrationSource {
        integrations: BTreeMap::from([(ProviderIdV1::new(provider).unwrap(), launcher)]),
    });
    test_provider_registry(provider, executable, false, source)
}

/// Several bundled providers' terminals, each running its `executable`.
pub(crate) fn test_terminal_provider_registry(
    providers: &[(&'static str, &'static str, &str)],
    claude_settings: &Path,
) -> AgentProviderRegistry {
    let source = Arc::new(StaticProviderRuntimeIntegrationSource {
        integrations: BTreeMap::from([
            (
                ProviderIdV1::new("codex").unwrap(),
                ProviderRuntimeIntegrationV1::NotificationCommand {
                    command: vec!["/fixture/managed-codex-notify.sh".into()],
                },
            ),
            (
                ProviderIdV1::new("claude").unwrap(),
                ProviderRuntimeIntegrationV1::SettingsFile {
                    path: claude_settings.to_str().unwrap().into(),
                },
            ),
        ]),
    });
    let mut registry = AgentProviderRegistry::default();
    for (extension, provider, executable) in providers {
        register_provider(
            &mut registry,
            BundledAgentProvider::new(
                extension,
                "Dure test terminal provider",
                provider,
                executable,
                source.clone(),
                test_structured_sessions([]),
            ),
        );
    }
    registry
}

fn test_provider_registry(
    provider: &str,
    executable: &str,
    structured: bool,
    source: Arc<dyn ProviderRuntimeIntegrationSource>,
) -> AgentProviderRegistry {
    let structured_sessions = test_structured_sessions(structured.then_some(provider));
    let mut registry = AgentProviderRegistry::default();
    register_provider(
        &mut registry,
        BundledAgentProvider::new(
            "dure.test.codex",
            "Dure test Codex provider",
            provider,
            executable,
            source,
            structured_sessions,
        ),
    );
    registry
}
