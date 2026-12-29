import { describe, expect, it } from "vitest";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { ProviderPreflightError } from "@/lib/agents/providerPreflight";
import {
	INSTALLABLE_PROVIDER_IDS,
	missingProviderInstallCommands,
	offeredProviderInstallCommand,
	providerInstallCommand,
	providerInstallExecutionCommand,
	providerInstallGuidanceForRun,
} from "@/lib/agents/providerInstallCommand";

describe("providerInstallGuidanceForRun", () => {
	const prepared = { provider: "claude", source: "local" } as const;
	const missing = {
		code: "agent_spawn_provider_unavailable",
		details: { reasonCode: "provider_executable_not_found" },
	};

	it("reuses the catalog for the failed Run's provider without launching or probing", () => {
		expect(providerInstallGuidanceForRun(missing, prepared, "macos")).toEqual({
			provider: "claude",
			command: providerInstallCommand("claude", "macos"),
		});
	});

	it("takes the backend's refusal to plan a launch without the CLI for a missing one (#4173)", () => {
		const refused = {
			code: "agent_spawn_provider_preflight_failed",
			details: { reasonCode: "provider_executable_unavailable" },
		};
		const command = providerInstallCommand("claude", "linux");
		expect(providerInstallGuidanceForRun(refused, prepared, "linux")).toEqual({ provider: "claude", command });
		expect(
			providerInstallGuidanceForRun(
				{ ...refused, details: { reasonCode: "provider_runtime_integration_unavailable" } }, prepared, "linux",
			),
		).toBeUndefined();
	});

	it("offers install for a local ProviderPreflightError only when absence is confirmed", () => {
		const base = {
			provider: "claude" as const,
			command: "claude",
			ready: false,
			status: "not_found" as const,
			message: "claude was not found",
			shell: "/bin/zsh",
			cwd: "/repo",
			environmentSource: "login_shell" as const,
			symlinkChain: [],
			executable: false,
			versionTimeoutMs: 10_000,
			recoveryRequiresUserApproval: true,
			suggestedRecovery: [],
		};
		expect(
			providerInstallGuidanceForRun(
				new ProviderPreflightError(base),
				prepared,
				"macos",
			),
		).toEqual({
			provider: "claude",
			command: providerInstallCommand("claude", "macos"),
		});
		expect(
			providerInstallGuidanceForRun(
				new ProviderPreflightError({
					...base,
					interactiveEnvironment: "timeout",
				}),
				prepared,
				"macos",
			),
		).toBeUndefined();
		expect(
			providerInstallGuidanceForRun(
				new ProviderPreflightError({
					...base,
					interactiveEnvironment: "failed",
				}),
				prepared,
				"macos",
			),
		).toBeUndefined();
	});

	it.each([
		"provider_executable_lookup_failed",
		"provider_executable_not_executable",
		"provider_executable_path_missing",
		"credential_unavailable",
		"future_reason",
	])("does not turn %s into installation advice", (reasonCode) => {
		expect(
			providerInstallGuidanceForRun(
				{ ...missing, details: { reasonCode } },
				prepared,
				"macos",
			),
		).toBeUndefined();
	});

	it("does not infer an installer from missing context, another failure, or an unsupported target", () => {
		expect(
			providerInstallGuidanceForRun(missing, undefined, "macos"),
		).toBeUndefined();
		expect(
			providerInstallGuidanceForRun(missing, prepared, "unknown"),
		).toBeUndefined();
		expect(
			providerInstallGuidanceForRun(
				{ ...missing, code: "authentication_failed" },
				prepared,
				"macos",
			),
		).toBeUndefined();
		expect(
			providerInstallGuidanceForRun(
				"provider_executable_not_found",
				prepared,
				"macos",
			),
		).toBeUndefined();
		expect(
			providerInstallGuidanceForRun(
				missing,
				{
					...prepared,
					provider: "opencode",
				},
				"macos",
			),
		).toBeUndefined();
	});

	it("guides a start on a Host's backend to the Host's installer, not this computer's", () => {
		expect(
			providerInstallGuidanceForRun(
				missing,
				{ ...prepared, source: "ssh" },
				"windows",
			),
		).toEqual({
			provider: prepared.provider,
			command: providerInstallCommand(prepared.provider, "linux"),
		});
	});

	it("guides an SSH start to the Host's POSIX installer only when the Host check names that CLI as missing", () => {
		const onHost = {
			code: "remote_provider_preflight_failed",
			reason: "executable_not_found",
			provider: "codex",
		};
		const ssh = { provider: "codex", source: "ssh" } as const;
		// This computer's platform does not pick the Host's installer.
		expect(providerInstallGuidanceForRun(onHost, ssh, "windows")).toEqual({
			provider: "codex",
			command: providerInstallCommand("codex", "linux"),
		});
		expect(providerInstallCommand("codex", "linux")).toBe(
			providerInstallCommand("codex", "macos"),
		);
		for (const [cause, context] of [
			[{ ...onHost, reason: "cwd_unavailable" }, ssh],
			[{ ...onHost, reason: undefined }, ssh],
			[{ ...onHost, provider: "claude" }, ssh],
			[onHost, { ...ssh, source: "local" }],
			[onHost, undefined],
			[
				{ ...onHost, provider: "opencode" },
				{ provider: "opencode", source: "ssh" },
			],
		] as const) {
			expect(
				providerInstallGuidanceForRun(cause, context, "macos"),
			).toBeUndefined();
		}
	});
});

describe("missingProviderInstallCommands", () => {
	it("offers a verified installer for each shown provider that was not detected", () => {
		expect(
			missingProviderInstallCommands(
				["claude", "codex", "gemini", "opencode", "qwen-code"],
				["codex"],
				"macos",
			),
		).toEqual([
			{ provider: "claude", command: providerInstallCommand("claude", "macos") },
			{ provider: "gemini", command: "npm install -g @google/gemini-cli" },
			{ provider: "qwen-code", command: "npm install -g @qwen-code/qwen-code@latest" },
		]);
	});

	it("offers nothing a person cannot see, and guesses nothing for an unknown desktop", () => {
		expect(missingProviderInstallCommands(["claude"], [], "macos")).toHaveLength(1);
		expect(missingProviderInstallCommands([], [], "macos")).toEqual([]);
		expect(missingProviderInstallCommands(["claude", "kimi"], [], "unknown")).toEqual([]);
	});
});

describe("providerInstallCommand", () => {
	it.each(["macos", "linux"] as const)(
		"uses the official Claude native installer on %s",
		(platform) => {
			expect(providerInstallCommand("claude", platform)).toBe(
				"curl -fsSL https://claude.ai/install.sh | bash",
			);
		},
	);

	it("uses Claude's native PowerShell installer on Windows", () => {
		expect(providerInstallCommand("claude", "windows")).toBe(
			'powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://claude.ai/install.ps1 | iex"',
		);
	});

	it("uses the Codex standalone installer on macOS and Linux", () => {
		expect(providerInstallCommand("codex", "macos")).toBe(
			"curl -fsSL https://chatgpt.com/codex/install.sh | sh",
		);
		expect(providerInstallCommand("codex", "linux")).toBe(
			"curl -fsSL https://chatgpt.com/codex/install.sh | sh",
		);
	});

	it("uses the Codex standalone installer for Windows", () => {
		expect(providerInstallCommand("codex", "windows")).toBe(
			'powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex"',
		);
	});

	it("does not guess an installer for an unknown desktop", () => {
		expect(providerInstallCommand("codex", "unknown")).toBeUndefined();
		expect(providerInstallCommand("claude", "unknown")).toBeUndefined();
	});

	it("offers every provider in the verified onboarding catalog", () => {
		expect(INSTALLABLE_PROVIDER_IDS).toEqual([
			"claude",
			"codex",
			"kimi",
			"gemini",
			"cursor",
			"pi",
			"hermes",
			"qwen-code",
			"antigravity",
		]);
		for (const provider of INSTALLABLE_PROVIDER_IDS) {
			if (provider !== "cursor") {
				expect(providerInstallCommand(provider, "windows")).toBeDefined();
			}
			expect(providerInstallCommand(provider, "macos")).toBeDefined();
			expect(providerInstallCommand(provider, "linux")).toBeDefined();
		}
	});

	it("offers no installer on Windows for an agent that can't run there yet", () => {
		const offered = missingProviderInstallCommands(
			[...INSTALLABLE_PROVIDER_IDS],
			[],
			"windows",
		).map(({ provider }) => provider);
		expect(offered).toEqual([
			"claude",
			"kimi",
			"gemini",
			"pi",
			"hermes",
			"qwen-code",
			"antigravity",
		]);
		expect(offeredProviderInstallCommand("codex", "windows")).toBeUndefined();
		expect(offeredProviderInstallCommand("codex", "macos")).toBe(
			providerInstallCommand("codex", "macos"),
		);
	});

	it("offers the installer on Windows when a start misses the program, Codex's for its cloud too", () => {
		const missed = (provider: "codex" | "gemini") =>
			providerInstallGuidanceForRun(
				{
					code: "agent_spawn_provider_unavailable",
					details: { reasonCode: "provider_executable_not_found" },
				},
				{ provider, source: "local" },
				"windows",
			)?.command;
		expect(missed("codex")).toBe(providerInstallCommand("codex", "windows"));
		expect(missed("gemini")).toBe(providerInstallCommand("gemini", "windows"));
	});

	it("offers Cursor's official POSIX installer and verifies its installed command", () => {
		for (const platform of ["macos", "linux"] as const) {
			const command = providerInstallCommand("cursor", platform);
			expect(command).toBe("curl -fsSL https://cursor.com/install | bash");
			expect(
				providerInstallExecutionCommand("cursor", command ?? "", platform),
			).toContain("cursor-agent");
		}
		expect(providerInstallCommand("cursor", "windows")).toBeUndefined();
	});

	it("uses the first-party Pi and Hermes installers", () => {
		expect(providerInstallCommand("pi", "windows")).toBe(
			"npm install -g @earendil-works/pi-coding-agent",
		);
		expect(providerInstallCommand("hermes", "windows")).toContain(
			"https://hermes-agent.nousresearch.com/install.ps1",
		);
		expect(providerInstallCommand("hermes", "linux")).toBe(
			"curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
		);
	});

	it.each(["macos", "linux"] as const)(
		"installs Antigravity with its official script and checks the agy it placed on %s",
		(platform) => {
			const command = providerInstallCommand("antigravity", platform) ?? "";
			expect(command).toBe(
				"curl -fsSL https://antigravity.google/cli/install.sh | bash",
			);
			expect(
				providerInstallExecutionCommand("antigravity", command, platform),
			).toContain(`| bash && "$HOME/.local/bin/agy" --version;`);
		},
	);

	it("keeps the displayed command unchanged and preserves the Windows exit receipt", () => {
		const command = providerInstallCommand("pi", "windows");
		expect(command).toBe("npm install -g @earendil-works/pi-coding-agent");
		expect(providerInstallExecutionCommand("pi", command ?? "", "windows")).toContain(
			'npm install -g @earendil-works/pi-coding-agent ^& set "_dure_exit=!errorlevel!" ^& ^>nul ping.exe -n 3 127.0.0.1 ^& exit /B !_dure_exit!',
		);
	});

	it("preserves an uncataloged command and its status across the POSIX attach grace period", () => {
		expect(
			providerInstallExecutionCommand(
				"opencode",
				"curl -fsSL 'https://example.test/install.sh' | sh",
				"linux",
			),
		).toBe(
			`sh -c 'curl -fsSL '"'"'https://example.test/install.sh'"'"' | sh; _dure_exit=$?; sleep 2; exit "$_dure_exit"'`,
		);
	});

	it("does not guess a wrapper for an unknown desktop", () => {
		expect(providerInstallExecutionCommand("claude", "install-agent", "unknown")).toBe(
			"install-agent",
		);
	});

	it("uses a multiline-safe Kimi installer on Windows", () => {
		const command = providerInstallCommand("kimi", "windows") ?? "";
		expect(providerInstallExecutionCommand("kimi", command, "windows")).toContain(
			'$script = irm \'https://code.kimi.com/kimi-code/install.ps1\'',
		);
	});

	it("uses a junction-safe noninteractive Hermes installer on Windows", () => {
		const command = providerInstallCommand("hermes", "windows") ?? "";
		const execution = providerInstallExecutionCommand(
			"hermes",
			command,
			"windows",
		);
		expect(execution).toContain("$PythonVersion = ");
		expect(execution).toContain("3.11.16");
		expect(execution).toContain(
			"-SkipSetup -SkipComputerUse -NonInteractive",
		);
		expect(execution.match(/& \$installer/g)).toHaveLength(2);
	});

	it.each([
		["claude", '"%USERPROFILE%\\.local\\bin\\claude.exe" --version'],
		[
			"codex",
			'where.exe /Q "%LOCALAPPDATA%\\Programs\\OpenAI\\Codex\\bin:codex.exe"',
		],
		["kimi", 'where.exe /Q "%USERPROFILE%\\.kimi-code\\bin:kimi.exe"'],
		["gemini", "where.exe /Q gemini"],
		[
			"hermes",
			'"%LOCALAPPDATA%\\hermes\\bin\\hermes.exe" --version ^>nul',
		],
		["antigravity", '"%LOCALAPPDATA%\\agy\\bin\\agy.exe" --version'],
	] as const)("verifies %s before treating its Windows install as successful", (provider, verification) => {
		const command = providerInstallCommand(provider, "windows") ?? "";
		expect(providerInstallExecutionCommand(provider, command, "windows")).toContain(
			`^&^& ${verification}`,
		);
	});
});

it("offers no installer after shutdown even with a stale visible list", () => {
	expect(INSTALLABLE_PROVIDER_IDS).not.toContain("codebuff");
	expect(missingProviderInstallCommands(["codebuff"], [], "linux")).toEqual([]);
	expect(offeredProviderInstallCommand("codebuff", "linux")).toBeUndefined();
});

it("withdraws existing installers when another provider shuts down", () => {
	const original = PROVIDERS.claude;
	try {
		PROVIDERS.claude = { ...original, shutdownDate: "2026-12-02" };
		expect(providerInstallCommand("claude", "linux")).toBeUndefined();
		expect(missingProviderInstallCommands(["claude"], [], "windows")).toEqual([]);
	} finally {
		PROVIDERS.claude = original;
	}
});
