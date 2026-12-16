import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { claimCliRequest } from "@/lib/cli/cliRequestBroker";
import { presenterAgentIdForSession } from "@/lib/files/filePresentation";
import { sshConfigHosts } from "@/lib/ipc";
import { isDureBackendProfileIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import {
	listRemotePorts,
	remotePortForwards,
	remotePortsSupported,
} from "@/lib/ipc/remotePorts";
import { prepareTrustedSshTarget } from "@/lib/ipc/sessions";
import { errorMessage } from "@/lib/payloadGuards";
import {
	forwardRemotePort,
	reopenSavedPortForwards,
	stopRemotePortForward,
} from "@/lib/ssh/remotePortForwardLifecycle";
import {
	failureWords,
	forwardedUrl,
	ownForwardAddress,
	type RemoteListeningPortV1,
	type RemotePortForwardV1,
	type RemotePortRow,
	remotePortRows,
} from "@/lib/ssh/remotePorts";
import { isPortForwardSaved } from "@/lib/ssh/savedPortForwards";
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
	sshProfilePinOf,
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

const pinDependencies = {
	isMainWindow: dependencies.isMainWindow,
	claim: dependencies.claim,
	hosts: lookupDependencies.hosts,
	pin: sshProfilePinOf,
};

export type CliHostPinDependencies = typeof pinDependencies;

const keyDependencies = {
	isMainWindow: dependencies.isMainWindow,
	claim: dependencies.claim,
	hosts: lookupDependencies.hosts,
	checkKey: sshHostKeyCheckOf,
	noteAsker,
};

export type CliHostKeyDependencies = typeof keyDependencies;

const portsDependencies = {
	isMainWindow: dependencies.isMainWindow,
	claim: dependencies.claim,
	hosts: lookupDependencies.hosts,
	supported: remotePortsSupported,
	list: async (hosts: readonly SshHostConfig[], hostId: string) =>
		(await listRemotePorts(await prepareTrustedSshTarget(hosts, hostId))).ports,
	forwards: remotePortForwards,
	kept: (hostId: string, remotePort: number) =>
		isPortForwardSaved(useStore.getState().savedPortForwards, hostId, remotePort),
	reopen: reopenSavedPortForwards,
	forward: forwardRemotePort,
	stop: stopRemotePortForward,
};

export type CliHostPortsDependencies = typeof portsDependencies;

function invalid(message: string): never {
	throw Object.assign(new Error(message), { code: "invalid_request" });
}

/** A fingerprint given on the command line: SHA256, as `ssh-keygen -l`
 *  prints it, or none. */
function givenFingerprint(value: unknown): string | undefined {
	return value === undefined ? undefined : sha256Fingerprint(value);
}

function sha256Fingerprint(value: unknown): string {
	if (typeof value !== "string" || !/^SHA256:[A-Za-z0-9+/]{43}$/.test(value))
		invalid(
			"fingerprint must be a SHA256 fingerprint as ssh-keygen -l prints it",
		);
	return value;
}

/** The keys a pin names, in order: 1 to 64 SHA256 fingerprints. */
function pinnedFingerprints(value: unknown): string[] {
	if (!Array.isArray(value) || value.length < 1 || value.length > 64)
		invalid("fingerprints must list 1 to 64 SHA256 fingerprints");
	return value.map(sha256Fingerprint);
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

/** Has the app pin a backend profile's host keys for `dure profiles add` and
 *  `dure backend install` (#2232): the keys it trusts for the registered
 *  Host now, where they are the ones the CLI verified the backend with. A
 *  refusal leaves the profile's copy as it was. */
export async function handleCliHostPin(
	params: Record<string, unknown>,
	reqId: string,
	deps: CliHostPinDependencies = pinDependencies,
) {
	if (!deps.isMainWindow() || !(await deps.claim(reqId))) return null;
	try {
		const fields = new Set(["hostId", "profileId", "name", "fingerprints"]);
		if (Object.keys(params).some((key) => !fields.has(key)))
			invalid("Unsupported SSH host field");
		if (!isDureBackendProfileIdV1(params.profileId))
			invalid("profileId must be a backend profile ID");
		const request = {
			profileId: params.profileId,
			name: text(params.name, "name", 255),
			fingerprints: pinnedFingerprints(params.fingerprints),
		};
		const host = registeredHost(params, deps.hosts());
		const answer = await deps.pin(host, request);
		return answer.state === "pinned"
			? { ok: true, pin: { changed: answer.changed, keys: answer.keys } }
			: { ok: false, error: { code: answer.code, message: answer.message } };
	} catch (error) {
		return { ok: false, error: failureDetail(error, "ssh_profile_pin_failed") };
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

function optionalPort(value: unknown, field: string): number | undefined {
	if (value === undefined) return undefined;
	if (
		typeof value !== "number" ||
		!Number.isInteger(value) ||
		value < 1 ||
		value > 65535
	)
		invalid(`${field} must be a port from 1 to 65535`);
	return value;
}

const cliForward = (forward: RemotePortForwardV1) => ({
	remotePort: forward.remotePort,
	localPort: forward.localPort,
	url: forwardedUrl(forward),
	...(forward.failure && { failure: forward.failure }),
});

/** `listening` is left out when the ports could not be read. */
const cliPortRow = (row: RemotePortRow, listed: boolean) => ({
	port: row.port,
	...(listed && { listening: row.listening }),
	...(row.processName !== undefined && { process: row.processName }),
	...(row.forward && { forward: cliForward(row.forward) }),
});

/** A registered Host's ports and this computer's forwards to them, for
 *  `dure client host ports`, after reopening the Host's kept forwards as its
 *  Ports do. `forward` forwards one first and `stop` stops one: a forward is
 *  kept until it is stopped. Only a port the Host user's own processes
 *  listen on now is forwarded, or one already forwarded. When only the
 *  listing fails, the answer still carries the forwards. */
export async function handleCliHostPorts(
	params: Record<string, unknown>,
	reqId: string,
	deps: CliHostPortsDependencies = portsDependencies,
) {
	if (!deps.isMainWindow() || !(await deps.claim(reqId))) return null;
	try {
		if (
			Object.keys(params).some(
				(key) => key !== "hostId" && key !== "forward" && key !== "stop",
			)
		)
			invalid("Unsupported SSH host field");
		const forward = optionalPort(params.forward, "forward");
		const stop = optionalPort(params.stop, "stop");
		if (forward !== undefined && stop !== undefined)
			invalid("Choose forward or stop, not both");
		const host = registeredHost(params, deps.hosts());
		if (!(await deps.supported().catch(() => false)))
			throw Object.assign(
				new Error("This Dure app can't forward a host's ports; update it"),
				{ code: "ssh_host_ports_unsupported" },
			);
		let listed: readonly RemoteListeningPortV1[] = [];
		let listError: string | undefined;
		const list = async () => {
			try {
				listed = await deps.list(deps.hosts(), host.id);
			} catch (error) {
				const message = errorMessage(error);
				listError =
					failureWords(message).trim() ||
					message.trim() ||
					"the Host gave no reason";
			}
		};
		await deps.reopen(host.id).catch((error) =>
			console.error("[remote port forwards]", error),
		);
		let stopped: { remotePort: number; forwarded: boolean } | undefined;
		if (stop !== undefined) {
			const forwarded =
				deps.kept(host.id, stop) ||
				(await deps.forwards(host.id)).some((open) => open.remotePort === stop);
			await deps.stop(host.id, stop);
			stopped = { remotePort: stop, forwarded };
		}
		await list();
		let forwarded: RemotePortForwardV1 | undefined;
		if (forward !== undefined) {
			// An open forward is kept again, where it connects already.
			const remoteAddress = ownForwardAddress(
				forward,
				listed,
				await deps.forwards(host.id),
			);
			if (remoteAddress === undefined) {
				throw Object.assign(
					new Error(
						listError === undefined
							? `Nothing of yours listens on port ${forward} there now; start it, then forward it`
							: `Dure couldn't read the ports there, so it forwards none: ${listError}`,
					),
					{
						code:
							listError === undefined
								? "ssh_host_port_not_listening"
								: "ssh_host_ports_unlisted",
					},
				);
			}
			forwarded = await deps.forward(host.id, {
				remotePort: forward,
				remoteAddress,
			});
		}
		const rows = remotePortRows(listed, await deps.forwards(host.id));
		return {
			ok: true,
			host: { id: host.id, name: host.name },
			ports: rows.map((row) => cliPortRow(row, listError === undefined)),
			...(listError !== undefined && { listError }),
			...(forwarded && { forwarded: cliForward(forwarded) }),
			...(stopped && { stopped }),
		};
	} catch (error) {
		return {
			ok: false,
			error: failureDetail(error, "ssh_host_ports_failed"),
		};
	}
}
