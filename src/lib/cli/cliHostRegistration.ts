import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { claimCliRequest } from "@/lib/cli/cliRequestBroker";
import { presenterAgentIdForSession } from "@/lib/files/filePresentation";
import { sshConfigHosts } from "@/lib/ipc";
import {
	sshConfigHostDraft,
	sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";
import { registerSshConfigHostDurably } from "@/lib/ssh/sshConfigRouteLifecycle";
import {
	createSshHostDurably,
	type SshHostRegistrationResult,
} from "@/lib/ssh/sshCredentialLifecycle";
import {
	sshHostKeyCheckOf,
	sshHostTrustedKeysOf,
} from "@/lib/ssh/sshHostTrust";
import { noteSshKeyAsker } from "@/lib/ssh/sshKeyCardState";
import { canonicalSshNetworkHost } from "@/lib/ssh/sshNetworkHost";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

/** Notes the Agent that runs in the Session `sessionId` as the one that asked
 *  about the key a check found waiting on a card. */
export function noteAsker(
	host: SshHostConfig,
	trust: Awaited<ReturnType<typeof sshHostKeyCheckOf>>,
	sessionId: string | undefined,
): void {
	if (!sessionId || trust?.state !== "unknown" || trust.ask?.state !== "waiting") return;
	if (typeof trust.fingerprint !== "string") return;
	const agentId = presenterAgentIdForSession(useStore.getState().agents, sessionId);
	if (agentId)
		noteSshKeyAsker(
			{ hostId: host.id, fingerprint: trust.fingerprint, since: trust.ask.since },
			agentId,
		);
}

const dependencies = {
	isMainWindow: () => getCurrentWebviewWindow().label === "main",
	claim: claimCliRequest,
	scan: sshConfigHosts,
	registerConfig: registerSshConfigHostDurably,
	create: createSshHostDurably,
	checkKey: sshHostKeyCheckOf,
	noteAsker,
};

export type CliHostRegistrationDependencies = typeof dependencies;

const lookupDependencies = {
	isMainWindow: dependencies.isMainWindow,
	claim: dependencies.claim,
	hosts: (): readonly SshHostConfig[] => useStore.getState().sshHosts,
	trustedKeys: sshHostTrustedKeysOf,
};

export type CliHostLookupDependencies = typeof lookupDependencies;

const keyDependencies = {
	isMainWindow: dependencies.isMainWindow,
	claim: dependencies.claim,
	hosts: lookupDependencies.hosts,
	checkKey: sshHostKeyCheckOf,
	noteAsker,
};

export type CliHostKeyDependencies = typeof keyDependencies;

function invalid(message: string): never {
	throw Object.assign(new Error(message), { code: "invalid_request" });
}

/** A fingerprint given on the command line: SHA256, as `ssh-keygen -l`
 *  prints it, or none. */
function givenFingerprint(value: unknown): string | undefined {
	if (value === undefined) return undefined;
	if (typeof value !== "string" || !/^SHA256:[A-Za-z0-9+/]{43}$/.test(value))
		invalid(
			"fingerprint must be a SHA256 fingerprint as ssh-keygen -l prints it",
		);
	return value;
}

/** The Session the CLI ran in, which names the Agent that asked about a
 *  key on the card; the CLI's word, never an identity Dure checked. */
function askerSession(value: unknown): string | undefined {
	return value === undefined ? undefined : text(value, "askerSessionId");
}

/** The registered Host `params.hostId` names. */
function registeredHost(
	params: Record<string, unknown>,
	hosts: readonly SshHostConfig[],
): SshHostConfig {
	const hostId = text(params.hostId, "hostId");
	const host = hosts.find((candidate) => candidate.id === hostId);
	if (!host) {
		throw Object.assign(
			new Error(`SSH host ${hostId} is not registered in this app`),
			{ code: "ssh_host_not_found" },
		);
	}
	return host;
}

function text(value: unknown, field: string, maximum = 512): string {
	if (
		typeof value !== "string" ||
		!value.trim() ||
		value.length > maximum ||
		[...value].some((character) => {
			const code = character.charCodeAt(0);
			return code < 32 || code === 127;
		})
	)
		invalid(`${field} must be a nonempty bounded string`);
	return value.trim();
}

/** `followsSshConfig` says whether the Host's connections follow its SSH
 *  config alias, which a backend profile for it then follows too. For such a
 *  Host, `knownHostsName` is the known_hosts name its connections check its
 *  key under: the alias's `HostKeyAlias` when it sets one. A CLI that reads
 *  the reply's `trust` pins those keys; the name serves CLIs that look the
 *  key up themselves. */
function publicHost(host: SshHostConfig) {
	const route = sshConfigRoute(host);
	return {
		id: host.id,
		name: host.name,
		host: host.host,
		port: host.port,
		user: host.user,
		auth: host.auth,
		sshConfigAlias: host.sshConfigAlias,
		followsSshConfig: route.sshConfigAlias !== undefined,
		knownHostsName: route.knownHostsName,
		keyPath: host.keyPath,
	};
}

function failureDetail(error: unknown, fallbackCode: string) {
	return {
		code:
			error && typeof error === "object" && "code" in error
				? String(error.code)
				: fallbackCode,
		message: error instanceof Error ? error.message : String(error),
	};
}

/** Connection fields of one registered Host and the keys trusted for it;
 *  secrets never leave the app. */
export async function handleCliHostLookup(
	params: Record<string, unknown>,
	reqId: string,
	deps: CliHostLookupDependencies = lookupDependencies,
) {
	if (!deps.isMainWindow() || !(await deps.claim(reqId))) return null;
	try {
		const host = registeredHost(params, deps.hosts());
		const trust = await deps.trustedKeys(host);
		return { ok: true, host: publicHost(host), ...(trust && { trust }) };
	} catch (error) {
		return { ok: false, error: failureDetail(error, "ssh_host_lookup_failed") };
	}
}

/** The key a registered Host's server shows now and whether it is trusted,
 *  for `dure client host key`. A `fingerprint` given on the command line is
 *  taken as `host add` takes it. */
export async function handleCliHostKey(
	params: Record<string, unknown>,
	reqId: string,
	deps: CliHostKeyDependencies = keyDependencies,
) {
	if (!deps.isMainWindow() || !(await deps.claim(reqId))) return null;
	try {
		const fields = new Set(["hostId", "fingerprint", "askerSessionId"]);
		if (Object.keys(params).some((key) => !fields.has(key)))
			invalid("Unsupported SSH host field");
		const fingerprint = givenFingerprint(params.fingerprint);
		const asker = askerSession(params.askerSessionId);
		const host = registeredHost(params, deps.hosts());
		const trust = await deps.checkKey(host, fingerprint);
		deps.noteAsker(host, trust, asker);
		return { ok: true, host: publicHost(host), ...(trust && { trust }) };
	} catch (error) {
		return { ok: false, error: failureDetail(error, "ssh_host_key_failed") };
	}
}

/** CLI and GUI registration share the durable Host and credential lifecycle.
 *  The receipt also says what key the Host's server shows, and whether it is
 *  trusted; that check never logs in to the Host. */
export async function handleCliHostRegistration(
	params: Record<string, unknown>,
	reqId: string,
	deps: CliHostRegistrationDependencies = dependencies,
) {
	if (!deps.isMainWindow() || !(await deps.claim(reqId))) return null;
	try {
		const fields = new Set([
			"sshConfigAlias",
			"host",
			"user",
			"port",
			"keyPath",
			"name",
			"fingerprint",
			"askerSessionId",
		]);
		if (Object.keys(params).some((key) => !fields.has(key)))
			invalid("Unsupported SSH host field");
		const fingerprint = givenFingerprint(params.fingerprint);
		const asker = askerSession(params.askerSessionId);
		const name =
			params.name === undefined ? undefined : text(params.name, "name");
		let registration: SshHostRegistrationResult;
		if (params.sshConfigAlias !== undefined) {
			if (
				["host", "user", "port", "keyPath"].some(
					(key) => params[key] !== undefined,
				)
			) {
				invalid(
					"Choose an SSH config alias or explicit connection fields, not both",
				);
			}
			const alias = text(params.sshConfigAlias, "sshConfigAlias");
			const scan = await deps.scan();
			const configured = scan.files
				.flatMap((file) => file.hosts)
				.find((host) => host.alias.toLowerCase() === alias.toLowerCase());
			if (!configured) {
				throw Object.assign(
					new Error(`SSH config alias ${alias} was not found`),
					{
						code: "ssh_config_host_not_found",
					},
				);
			}
			const draft = sshConfigHostDraft(configured, scan.defaultUser);
			text(draft.user, "user");
			registration = await deps.registerConfig({
				...draft,
				name: name ?? draft.name,
			});
		} else {
			const inputHost = text(params.host, "host");
			const host =
				canonicalSshNetworkHost(inputHost) ??
				(/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(inputHost)
					? inputHost.toLowerCase()
					: undefined);
			if (!host) invalid("host must be a hostname or IP address");
			const user = text(params.user, "user");
			if (user.startsWith("-") || /\s/.test(user))
				invalid("user must be an SSH account name");
			const port = params.port ?? 22;
			if (
				typeof port !== "number" ||
				!Number.isInteger(port) ||
				port < 1 ||
				port > 65535
			) {
				invalid("port must be an integer from 1 to 65535");
			}
			const keyPath =
				params.keyPath === undefined
					? undefined
					: text(params.keyPath, "keyPath", 4096);
			registration = await deps.create({
				name: name ?? `${user}@${host}`,
				host,
				user,
				port,
				auth: keyPath ? "key" : "auto",
				keyPath,
			});
		}
		const trust = await deps.checkKey(registration.host, fingerprint);
		deps.noteAsker(registration.host, trust, asker);
		return {
			ok: true,
			registration: {
				host: publicHost(registration.host),
				created: registration.created,
				persisted: true,
				...(trust && { trust }),
			},
		};
	} catch (error) {
		return { ok: false, error: failureDetail(error, "ssh_host_add_failed") };
	}
}
