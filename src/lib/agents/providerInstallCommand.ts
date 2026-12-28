/** Verified provider installers for onboarding; unknown targets stay unset. */

import { ProviderPreflightError } from "@/lib/agents/providerPreflight";
import { preflightDisplay } from "@/lib/agents/providerPreflightStatus";
import { cannotRunHere } from "@/lib/agents/windowsLimits";
import { t } from "@/lib/i18n";
import { asRecord } from "@/lib/payloadGuards";
import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import type { Provider } from "@/types";
import { POSIX_PROVIDER_INSTALLERS } from "../../../cli/lib/contracts/provider-installers.mjs";

export interface ProviderInstallCommand {
	provider: Provider;
	command: string;
}

/** Every SSH Host runs Linux or Apple-silicon macOS (the only remote backends
 * Dure bundles), and the POSIX installers are the same on both. */
export const SSH_HOST_PLATFORM: DesktopPlatform = "linux";

/** Project a confirmed failure using the original Run's provider and host.
 * Reading the guide neither probes nor executes an installer. */
export function providerInstallGuidanceForRun(
	cause: unknown,
	context: { provider: Provider; source: "local" | "ssh" } | null | undefined,
	platform: DesktopPlatform = detectDesktopPlatform(),
): ProviderInstallCommand | undefined {
	const failure = asRecord(cause);
	// The backend of the machine the agent starts on found no CLI there. While it
	// plans the launch, it says so in one word for any CLI it can't run.
	const reason = asRecord(failure?.details)?.reasonCode;
	const backendMissesIt =
		(failure?.code === "agent_spawn_provider_unavailable" && reason === "provider_executable_not_found") ||
		(failure?.code === "agent_spawn_provider_preflight_failed" && reason === "provider_executable_unavailable");
	// Nor did the login shell of an SSH Host the app starts it on itself.
	const hostMissesIt =
		context?.source === "ssh" &&
		failure?.code === "remote_provider_preflight_failed" &&
		failure.reason === "executable_not_found" &&
		failure.provider === context.provider;
	const localPreflightMissesIt =
		context?.source === "local" &&
		cause instanceof ProviderPreflightError &&
		cause.preflight.provider === context.provider &&
		preflightDisplay(cause.preflight).key === "missing";
	if (!context || !(backendMissesIt || hostMissesIt || localPreflightMissesIt))
		return undefined;
	const { provider } = context;
	const target = context.source === "ssh" ? SSH_HOST_PLATFORM : platform;
	const command =
		target === "unknown" ? undefined : startableInstallCommand(provider, target);
	return command ? { provider, command } : undefined;
}

type ProviderInstallCommands = (
	| {
			readonly npmPackage: string;
			readonly platforms?: never;
		}
	| {
			readonly npmPackage?: never;
			readonly platforms: Partial<Record<DesktopPlatform, string>>;
		}
) & {
	readonly executionPlatforms?: Partial<Record<DesktopPlatform, string>>;
	readonly verificationPlatforms?: Partial<Record<DesktopPlatform, string>>;
};

export const NODE_NPM_INSTALL_GUIDE =
	"https://docs.npmjs.com/downloading-and-installing-node-js-and-npm/";

/** Providers with a verified first-party install path. Onboarding derives its
 * rows from this catalog instead of maintaining a Claude/Codex special case. */
export const INSTALLABLE_PROVIDER_IDS = [
	"claude",
	"codex",
	"kimi",
	"gemini",
	"cursor",
	"pi",
	"hermes",
	"qwen-code",
	"antigravity",
] as const satisfies readonly Provider[];

/** Some Windows execution policies allow an exact uv-managed Python binary but
 * reject uv's minor-version directory junction. Pin the current Hermes Python
 * patch release and retry once because the first pass may replace an incomplete
 * checkout after provisioning Python beneath it. Optional setup stays outside
 * the download action so its terminal can close deterministically. */
const HERMES_WINDOWS_INSTALL_EXECUTION =
	`powershell -NoProfile -ExecutionPolicy Bypass -Command "$source = irm 'https://hermes-agent.nousresearch.com/install.ps1'; $needle = '$PythonVersion = ' + [char]34 + '3.11' + [char]34; $replacement = '$PythonVersion = ' + [char]34 + '3.11.16' + [char]34; $patched = $source.Replace($needle, $replacement); if ($patched -eq $source) { throw 'Hermes installer Python compatibility point changed' }; $installer = [scriptblock]::Create($patched); & $installer -SkipSetup -SkipComputerUse -NonInteractive; $launcher = Join-Path $env:LOCALAPPDATA 'hermes\\bin\\hermes.exe'; if (-not (Test-Path -LiteralPath $launcher)) { & $installer -SkipSetup -SkipComputerUse -NonInteractive }"`;

/** Matches the first-party installer's public launcher layout (#744). Code and
 * data directories do not identify the public command. Keep lookup failures in
 * a subshell so the shared wrapper still preserves its exit/attachment receipt.
 */
const HERMES_POSIX_INSTALL_VERIFICATION = [
	"(",
	'_dure_hermes_bin="$HOME/.local/bin";',
	`case "\${TERMUX_VERSION:+termux}:\${PREFIX:-}" in`,
	`termux:*|*com.termux/files/usr*) _dure_hermes_bin="\${PREFIX:-$HOME/.local}/bin" ;;`,
	`*) if [ -z "\${HERMES_INSTALL_DIR:-}" ] && [ ! -d "\${HERMES_HOME:-$HOME/.hermes}/hermes-agent/.git" ]; then`,
	'_dure_hermes_os=$(uname -s) || exit "$?";',
	'if [ "$_dure_hermes_os" = Linux ]; then',
	'_dure_hermes_uid=$(id -u) || exit "$?";',
	'if [ "$_dure_hermes_uid" = 0 ]; then _dure_hermes_bin=/usr/local/bin; fi;',
	"fi; fi ;;",
	"esac;",
	'"$_dure_hermes_bin/hermes" --version',
	")",
].join(" ");

/** Beside each provider's script for macOS and Linux (`POSIX_PROVIDER_INSTALLERS`). */
const COMMANDS: Partial<Record<Provider, ProviderInstallCommands>> = {
	claude: {
		platforms: {
			windows:
				'powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://claude.ai/install.ps1 | iex"',
		},
		executionPlatforms: {
			windows:
				`powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference = 'Stop'; iex (irm 'https://claude.ai/install.ps1')"`,
		},
		verificationPlatforms: {
			macos: '"$HOME/.local/bin/claude" --version',
			linux: '"$HOME/.local/bin/claude" --version',
			windows: '"%USERPROFILE%\\.local\\bin\\claude.exe" --version',
		},
	},
	codex: {
		platforms: {
			windows:
				'powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex"',
		},
		verificationPlatforms: {
			windows:
				'where.exe /Q "%LOCALAPPDATA%\\Programs\\OpenAI\\Codex\\bin:codex.exe"',
		},
	},
	kimi: {
		platforms: {
			windows:
				'powershell -NoProfile -ExecutionPolicy Bypass -Command "irm \'https://code.kimi.com/kimi-code/install.ps1\' | iex"',
		},
		executionPlatforms: {
			windows:
				'powershell -NoProfile -ExecutionPolicy Bypass -Command "$script = irm \'https://code.kimi.com/kimi-code/install.ps1\'; iex $script"',
		},
		verificationPlatforms: {
			macos: `"\${KIMI_INSTALL_DIR:-$HOME/.kimi-code}/bin/kimi" --version`,
			linux: `"\${KIMI_INSTALL_DIR:-$HOME/.kimi-code}/bin/kimi" --version`,
			windows:
				'where.exe /Q "%USERPROFILE%\\.kimi-code\\bin:kimi.exe"',
		},
	},
	gemini: {
		npmPackage: "@google/gemini-cli",
		verificationPlatforms: { windows: "where.exe /Q gemini" },
	},
	cursor: {
		platforms: {},
		verificationPlatforms: {
			macos: '"$HOME/.local/bin/cursor-agent" --version',
			linux: '"$HOME/.local/bin/cursor-agent" --version',
		},
	},
	pi: { npmPackage: "@earendil-works/pi-coding-agent" },
	hermes: {
		platforms: {
			windows:
				'powershell -NoProfile -ExecutionPolicy Bypass -Command "iex (irm \'https://hermes-agent.nousresearch.com/install.ps1\')"',
		},
		executionPlatforms: {
			windows: HERMES_WINDOWS_INSTALL_EXECUTION,
		},
		verificationPlatforms: {
			macos: HERMES_POSIX_INSTALL_VERIFICATION,
			linux: HERMES_POSIX_INSTALL_VERIFICATION,
			windows:
				'"%LOCALAPPDATA%\\hermes\\bin\\hermes.exe" --version ^>nul',
		},
	},
	"qwen-code": { npmPackage: "@qwen-code/qwen-code@latest" },
	// The installer places agy in ~/.local/bin (%LOCALAPPDATA%\agy\bin on
	// Windows) and exits 0 when agy is already there.
	antigravity: {
		platforms: {
			windows:
				'powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://antigravity.google/cli/install.ps1 | iex"',
		},
		verificationPlatforms: {
			macos: '"$HOME/.local/bin/agy" --version',
			linux: '"$HOME/.local/bin/agy" --version',
			windows: '"%LOCALAPPDATA%\\agy\\bin\\agy.exe" --version',
		},
	},
};

/** The verified installers for shown providers whose CLI was not detected —
 *  the "install another agent" list onboarding and Settings render. */
export function missingProviderInstallCommands(
	visible: readonly Provider[],
	installed: readonly Provider[],
	platform: DesktopPlatform = detectDesktopPlatform(),
): ProviderInstallCommand[] {
	return INSTALLABLE_PROVIDER_IDS.flatMap((provider) => {
		if (!visible.includes(provider) || installed.includes(provider)) return [];
		const command = offeredProviderInstallCommand(provider, platform);
		return command ? [{ provider, command }] : [];
	});
}

/** None for what npm installs on Windows: a `.cmd` file, which Dure can't start. */
function startableInstallCommand(
	provider: Provider,
	platform: DesktopPlatform,
): string | undefined {
	if (platform === "windows" && providerInstallUsesNpm(provider)) return;
	return providerInstallCommand(provider, platform);
}

/** The installer Dure offers for agents on this computer. Codex can't run on
 * Windows; its cloud needs the program there, which a failed start offers. */
export function offeredProviderInstallCommand(
	provider: Provider,
	platform: DesktopPlatform = detectDesktopPlatform(),
): string | undefined {
	if (cannotRunHere(provider, { hostId: null }, platform)) return;
	return startableInstallCommand(provider, platform);
}

export function providerInstallUsesNpm(provider: Provider): boolean {
	return COMMANDS[provider]?.npmPackage !== undefined;
}

export function providerInstallCommand(
	provider: Provider,
	platform: DesktopPlatform = detectDesktopPlatform(),
): string | undefined {
	const commands = COMMANDS[provider];
	const script = POSIX_PROVIDER_INSTALLERS[provider];
	if (script && (platform === "macos" || platform === "linux")) {
		const { url, shell } = script;
		return `curl -fsSL ${url} | ${shell}`;
	}
	return commands?.npmPackage
		? `npm install -g ${commands.npmPackage}`
		: commands?.platforms?.[platform];
}

const INSTALLER_EXIT_RECEIPT_GRACE_SECONDS = 2;

function shellSingleQuote(value: string): string {
	return `'${value.split("'").join(`'"'"'`)}'`;
}

/** Keep a fast installer alive just long enough for its newly-added terminal
 * pane to attach. The official command shown/copied by onboarding stays
 * untouched; only execution receives this wrapper. The wrapper preserves the
 * installer or configured post-install verification status for closeOnSuccess.
 * Prerequisites are checked in this same shell, so a separate environment probe
 * cannot veto an installer.
 */
export function providerInstallExecutionCommand(
	provider: Provider,
	command: string,
	platform: DesktopPlatform = detectDesktopPlatform(),
): string {
	const providerCommands = COMMANDS[provider];
	const executionCommand =
		providerCommands?.executionPlatforms?.[platform] ?? command;
	const verificationCommand =
		providerCommands?.verificationPlatforms?.[platform];
	const usesNpm = providerInstallUsesNpm(provider);
	const missingMessage = usesNpm
		? t("onboarding.install.npmUnavailable", { url: NODE_NPM_INSTALL_GUIDE })
		: "";
	if (platform === "windows") {
		// Encode copy as data: cmd metacharacters and localized text must not
		// become commands. PowerShell runs only when a prerequisite is missing.
		const encodedMessage = btoa(
			String.fromCharCode(...new TextEncoder().encode(missingMessage)),
		);
		return [
			"cmd.exe /D /Q /V:ON /C",
			usesNpm
				? `where.exe /Q node ^&^& where.exe /Q npm ^|^| powershell.exe -NoProfile -Command "[Console]::OutputEncoding = [Text.UTF8Encoding]::new(); [Console]::Error.WriteLine([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${encodedMessage}'))); exit 127" ^&^&`
				: undefined,
			executionCommand,
			verificationCommand ? `^&^& ${verificationCommand}` : undefined,
			'^& set "_dure_exit=!errorlevel!"',
			`^& ^>nul ping.exe -n ${INSTALLER_EXIT_RECEIPT_GRACE_SECONDS + 1} 127.0.0.1`,
			"^& exit /B !_dure_exit!",
		]
			.filter((part): part is string => part !== undefined)
			.join(" ");
	}
	if (platform === "macos" || platform === "linux") {
		const script = POSIX_PROVIDER_INSTALLERS[provider];
		// Receive the complete script before starting its interpreter. A failed
		// curl must not execute a partial installer or become an empty success.
		const installCommand = script
			? `_dure_script=$(curl -fsSL ${shellSingleQuote(script.url)}) && printf '%s\\n' "$_dure_script" | ${script.shell}`
			: executionCommand;
		const verifiedCommand = verificationCommand
			? `${installCommand} && ${verificationCommand}`
			: installCommand;
		const installation = usesNpm
			? `if command -v node >/dev/null 2>&1 && command -v npm >/dev/null 2>&1; then ${verifiedCommand}; _dure_exit=$?; else printf '%s\\n' ${shellSingleQuote(missingMessage)} >&2; _dure_exit=127; fi`
			: `${verifiedCommand}; _dure_exit=$?`;
		return `sh -c ${shellSingleQuote(`${installation}; sleep ${INSTALLER_EXIT_RECEIPT_GRACE_SECONDS}; exit "$_dure_exit"`)}`;
	}
	return command;
}
