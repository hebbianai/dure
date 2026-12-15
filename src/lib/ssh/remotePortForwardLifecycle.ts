import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import {
	closeRemotePortForward,
	closeRemotePortForwardsOf,
	listRemotePorts,
	openRemotePortForward,
	remotePortForwards,
	remotePortsSupported,
} from "@/lib/ipc/remotePorts";
import { prepareTrustedSshTarget } from "@/lib/ipc/sessions";
import { errorMessage } from "@/lib/payloadGuards";
import {
	addressPort,
	forwardedPageUrl,
	ownForwardAddress,
	type RemotePortForwardV1,
} from "@/lib/ssh/remotePorts";
import {
	isPortForwardSaved,
	type SavedPortForwardV1,
	savedPortForwardsOf,
} from "@/lib/ssh/savedPortForwards";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

/** The Hosts whose forwards close when the Host list goes from `previous` to
 *  `current`: those removed, and those that now lead elsewhere (another
 *  address, account, credential or route). A rename keeps them. */
export function hostsLosingForwards(
	previous: readonly SshHostConfig[],
	current: readonly SshHostConfig[],
): string[] {
	const now = new Map(current.map((host) => [host.id, host]));
	return previous
		.filter((host) => !sameSshHostOperationalIdentity(now.get(host.id), host))
		.map((host) => host.id);
}

/** A forward dials its Host as it was when the forward opened, so it closes,
 *  and is forgotten, once the Host is removed or leads elsewhere, whichever
 *  writer changed the list. Both are idempotent, so every window may watch. */
export function startRemotePortForwardLifecycle(): () => void {
	return useStore.subscribe((state, previous) => {
		if (state.sshHosts === previous.sshHosts) return;
		const losing = hostsLosingForwards(previous.sshHosts, state.sshHosts);
		if (losing.length === 0) return;
		useStore.getState().forgetHostsPortForwards(losing);
		for (const hostId of losing) {
			void closeRemotePortForwardsOf(hostId).catch((error) =>
				console.error("[remote port forwards]", error),
			);
		}
	});
}

/** The Host as it is saved now, with the list it is planned against. */
function savedHost(hostId: string) {
	const hosts = useStore.getState().sshHosts;
	return { hosts, host: hosts.find((candidate) => candidate.id === hostId) };
}

/** Whether `host` is still saved as it was: a forward opened for it while it
 *  was removed or moved closes again, since the lifecycle above closed only
 *  what was open when it changed. */
const hostUnchanged = (host: SshHostConfig) =>
	sameSshHostOperationalIdentity(savedHost(host.id).host, host);

const closeQuietly = (hostId: string, remotePort: number) =>
	closeRemotePortForward(hostId, remotePort).catch((error) =>
		console.error("[remote port forwards]", error),
	);

const opening = (port: Pick<SavedPortForwardV1, "remotePort" | "remoteAddress">) => ({
	port: port.remotePort,
	forwardAddress: port.remoteAddress,
});

/** Forwards `port` on the Host to this computer, and keeps the forward for
 *  later launches until it is stopped. */
export async function forwardRemotePort(
	hostId: string,
	port: Pick<SavedPortForwardV1, "remotePort" | "remoteAddress">,
): Promise<RemotePortForwardV1> {
	const { hosts, host } = savedHost(hostId);
	const target = await prepareTrustedSshTarget(hosts, hostId);
	const forward = await openRemotePortForward(target, opening(port));
	if (!host || !hostUnchanged(host)) {
		await closeQuietly(hostId, forward.remotePort);
		throw new Error(
			"remote_port_forward_host_changed: the Host changed while its forward opened",
		);
	}
	useStore.getState().rememberPortForward(host, forward);
	return forward;
}

/** Forgets the forward, then stops it, so nothing reopens it meanwhile. */
export async function stopRemotePortForward(
	hostId: string,
	remotePort: number,
): Promise<void> {
	useStore.getState().forgetPortForward(hostId, remotePort);
	await closeRemotePortForward(hostId, remotePort);
}

/** The Host's page `url`, an address that names the Host itself, as this
 *  computer opens it: through the open forward of its port, or through one
 *  forwarded now when the Host user's own process listens there. When none
 *  of theirs does, `notListening` names the port and nothing opens. */
export async function forwardHostPage(
	hostId: string,
	url: string,
): Promise<{ readonly page: string } | { readonly notListening: number }> {
	const remotePort = addressPort(url);
	if (remotePort === undefined) {
		throw new Error(`remote_port_forward_invalid: ${url} names no TCP port`);
	}
	const { hosts, host } = savedHost(hostId);
	const forwards = await remotePortForwards(hostId);
	const open = forwards.find((forward) => forward.remotePort === remotePort);
	if (open) return { page: forwardedPageUrl(url, open) };
	const target = await prepareTrustedSshTarget(hosts, hostId);
	const listed = (await listRemotePorts(target)).ports;
	// The port is the person's own on the Host the listing read, so it is
	// forwarded only while that Host is the one saved.
	if (!host || !hostUnchanged(host)) {
		throw new Error(
			"remote_port_forward_host_changed: the Host changed while its ports were read",
		);
	}
	const remoteAddress = ownForwardAddress(remotePort, listed, forwards);
	if (remoteAddress === undefined) return { notListening: remotePort };
	const forward = await forwardRemotePort(hostId, { remotePort, remoteAddress });
	return { page: forwardedPageUrl(url, forward) };
}

/** Opens the Host's kept forwards that are not open: at launch, and again
 *  when its Ports open after a launch could not. Each opens on its own; one
 *  the app refuses as malformed is forgotten. A forward stopped, or a Host
 *  changed, while one opened closes it again. */
export async function reopenSavedPortForwards(hostId: string): Promise<void> {
	const { hosts, host } = savedHost(hostId);
	const kept = () =>
		savedPortForwardsOf(useStore.getState().savedPortForwards, hostId);
	if (!host || kept().length === 0) return;
	const open = new Set(
		(await remotePortForwards(hostId)).map((forward) => forward.remotePort),
	);
	const missing = kept().filter((forward) => !open.has(forward.remotePort));
	if (missing.length === 0 || !hostUnchanged(host)) return;
	const target = await prepareTrustedSshTarget(hosts, hostId);
	const failures: string[] = [];
	for (const port of missing) {
		try {
			const forward = await openRemotePortForward(target, opening(port));
			if (
				!hostUnchanged(host) ||
				!isPortForwardSaved(
					useStore.getState().savedPortForwards,
					hostId,
					forward.remotePort,
				)
			) {
				await closeQuietly(hostId, forward.remotePort);
			}
		} catch (error) {
			const message = errorMessage(error);
			if (message.startsWith("remote_port_forward_invalid:")) {
				useStore.getState().forgetPortForward(hostId, port.remotePort);
			}
			failures.push(`${port.remotePort}: ${message}`);
		}
	}
	if (failures.length > 0) throw new Error(failures.join("\n"));
}

/** The main window reopens every Host's kept forwards once the app's saved
 *  state has loaded. A forward only listens here until something connects,
 *  so this dials no Host. */
export function startSavedPortForwardReopening(): () => void {
	let started = false;
	const reopen = () => {
		if (started || !useStore.persist.hasHydrated()) return;
		started = true;
		void reopenEverySavedForward();
	};
	const stop = useStore.persist.onFinishHydration(reopen);
	reopen();
	return stop;
}

async function reopenEverySavedForward(): Promise<void> {
	if (!(await remotePortsSupported().catch(() => false))) return;
	const hostIds = new Set(
		Object.values(useStore.getState().savedPortForwards).map(
			(forward) => forward.hostId,
		),
	);
	for (const hostId of hostIds) {
		await reopenSavedPortForwards(hostId).catch((error) =>
			console.error("[remote port forwards]", error),
		);
	}
}
