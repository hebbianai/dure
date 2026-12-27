import {
	assertCredentialOverlayVersion,
	credentialOverlayMinimumVersion,
} from "@/lib/agents/providerCredentials";
import { providerExecutable } from "@/lib/agents/providerPreflight";
import {
	providerCredentialCapability,
	remoteAccountDir,
	remoteLoginCmd,
} from "@/lib/agents/providers";
import {
	ServerSignInNeededError,
	type ServerSignInTarget,
} from "@/lib/agents/serverSignIn";
import {
	hostToOpts,
	type RemoteAccountOverlayReceipt,
	sshCopyAccount,
	sshExecOnce,
	sshPrepareAccountOverlay,
} from "@/lib/ipc";
import { t } from "@/lib/i18n";
import { shellQuote } from "@/lib/platform/shell";
import {
	type AccountProfile,
	PROVIDERS,
	type Provider,
	type SshHostConfig,
} from "@/types";

/** Whole stdout lines the Host check prints for the failures it can name. No
 *  shell or CLI prints these, so login-shell noise cannot pass for them. */
const PREFLIGHT_FAILURE_LINES = {
	cwd_unavailable: "dure.remote-preflight.v1:cwd_unavailable",
	executable_not_found: "dure.remote-preflight.v1:executable_not_found",
} as const;

type RemoteProviderPreflightReason = keyof typeof PREFLIGHT_FAILURE_LINES;

class RemoteProviderPreflightError extends Error {
	readonly code = "remote_provider_preflight_failed";

	constructor(
		readonly provider: Provider,
		readonly status: number,
		message: string,
		readonly reason?: RemoteProviderPreflightReason,
	) {
		super(message);
		this.name = "RemoteProviderPreflightError";
	}
}

/** Run `step`; when it fails, print the reason's line and stop with `status`. */
function namedFailure(
	step: string,
	reason: RemoteProviderPreflightReason,
	status: number,
): string {
	return `{ ${step} || { printf '%s\\n' ${shellQuote(PREFLIGHT_FAILURE_LINES[reason])}; exit ${status}; }; }`;
}

function failureReason(
	stdout: string,
): RemoteProviderPreflightReason | undefined {
	const lines = new Set(stdout.split("\n").map((line) => line.trim()));
	return (
		Object.keys(PREFLIGHT_FAILURE_LINES) as RemoteProviderPreflightReason[]
	).find((reason) => lines.has(PREFLIGHT_FAILURE_LINES[reason]));
}

function withoutFailureLines(text: string): string {
	const marks = new Set<string>(Object.values(PREFLIGHT_FAILURE_LINES));
	return text
		.split("\n")
		.filter((line) => !marks.has(line.trim()))
		.join("\n")
		.trim();
}

export interface RemoteAccountLaunchPreflight {
	version: string;
	overlay?: RemoteAccountOverlayReceipt;
}

export interface RemoteAccountLaunchPreflightOptions {
	requireCredential?: boolean;
	remoteProfileDirectory?: string;
	/** The person chose to share this computer's sign-in with the server. */
	sharedSignInChosen?: boolean;
}

/** Classify the existing adapter refusal, never a generic SSH/launch failure. */
function isRefusal(error: unknown, code: string): boolean {
	if (error && typeof error === "object" && "code" in error) {
		return error.code === code;
	}
	const message = error instanceof Error ? error.message : String(error);
	return new RegExp(`^(?:Error: )?${code}(?::|$)`).test(message);
}

/** Login provisions the same profile but cannot require its missing credential. */
export async function prepareRemoteAccountLogin({
	host,
	account,
	cwd,
}: ServerSignInTarget): Promise<{ commandLine: string; signedIn: boolean }> {
	const { overlay } = await preflightRemoteAccountLaunch(
		host,
		account.provider,
		cwd,
		account,
		{ requireCredential: false },
	);
	return {
		commandLine: remoteLoginCmd(account),
		signedIn: overlay?.credentialPresent === true,
	};
}

/** Copies this computer's sign-in to a server that has none for the account,
 * which the person chose. */
export async function shareSignInWithServer({
	host,
	account,
	cwd,
}: ServerSignInTarget): Promise<void> {
	await preflightRemoteAccountLaunch(host, account.provider, cwd, account, {
		sharedSignInChosen: true,
	});
}

/** Verify the provider and reviewed overlay version before any remote profile
 * mutation. Provisioning is then performed by the backend-owned shell program.
 * Callers must finish this entire preflight before stopping a live session. */
export async function preflightRemoteAccountLaunch(
	host: SshHostConfig,
	provider: Provider,
	cwd: string,
	account?: AccountProfile,
	options: RemoteAccountLaunchPreflightOptions = {},
): Promise<RemoteAccountLaunchPreflight> {
	const {
		requireCredential = true,
		remoteProfileDirectory,
		sharedSignInChosen = false,
	} = options;
	const profileDirectory =
		remoteProfileDirectory ?? (account ? remoteAccountDir(account) : undefined);
	const needsVersion =
		profileDirectory && credentialOverlayMinimumVersion(provider);
	const executable = providerExecutable(provider);
	const inner = [
		namedFailure(`cd ${shellQuote(cwd)}`, "cwd_unavailable", 1),
		`export PATH="\${PATH:+$PATH:}$HOME/.local/bin"`,
		// As in the launch, a failed nvm fallback does not end the check: the
		// lookup below names what is missing.
		`{ if ! command -v ${shellQuote(executable)} >/dev/null 2>&1 && [ -s "$HOME/.nvm/nvm.sh" ]; then NVM_DIR="$HOME/.nvm"; export NVM_DIR; . "$NVM_DIR/nvm.sh"; nvm use --silent node >/dev/null; fi || :; }`,
		namedFailure(
			`command -v ${shellQuote(executable)} >/dev/null`,
			"executable_not_found",
			127,
		),
		...(needsVersion ? [`${shellQuote(executable)} --version`] : []),
	].join(" && ");
	// Match the managed launch's non-interactive shell and user-local installs.
	// The NVM fallback supplies its PATH without interactive shell startup.
	const command = `remote_shell=\${SHELL:-/bin/sh}; "$remote_shell" -lc ${shellQuote(inner)}`;
	const result = await sshExecOnce(hostToOpts(host), command);
	const diagnostic = `${result.stdout}\n${result.stderr}`.trim();
	if (result.code !== 0) {
		const reason = failureReason(result.stdout);
		throw new RemoteProviderPreflightError(
			provider,
			result.code,
			reason === "executable_not_found"
				? t("agents.remote.cliNotFound", {
						provider: PROVIDERS[provider].label,
						host: host.name,
						command: executable,
					})
				: withoutFailureLines(diagnostic) ||
						`${provider} is unavailable on the remote host`,
			reason,
		);
	}

	const version = needsVersion ? diagnostic : "";
	if (
		!profileDirectory ||
		providerCredentialCapability(provider).credentialSelection !==
			"per_process_credential_overlay"
	) {
		return { version };
	}
	assertCredentialOverlayVersion(provider, version);
	const overlay = await sshPrepareAccountOverlay(
		hostToOpts(host),
		provider,
		profileDirectory,
		requireCredential,
	).catch(async (error: unknown) => {
		if (
			!requireCredential ||
			!isRefusal(error, "remote_credential_unavailable") ||
			!account ||
			account.provider !== provider ||
			profileDirectory !== remoteAccountDir(account)
		) {
			throw error;
		}
		await sshCopyAccount(
			hostToOpts(host),
			provider,
			account.dir,
			profileDirectory,
			sharedSignInChosen,
		).catch((cause: unknown) => {
			if (isRefusal(cause, "remote_credential_copy_needs_choice")) {
				throw new ServerSignInNeededError(account.name, host.name);
			}
			// Nothing here to copy: signing in on the server is the way on. A
			// copy the person chose says why it failed.
			if (
				!sharedSignInChosen &&
				isRefusal(cause, "credential_transfer_unavailable")
			) {
				throw new ServerSignInNeededError(account.name, host.name, false);
			}
			throw cause;
		});
		return sshPrepareAccountOverlay(
			hostToOpts(host),
			provider,
			profileDirectory,
			true,
		);
	});
	return { version, overlay };
}
