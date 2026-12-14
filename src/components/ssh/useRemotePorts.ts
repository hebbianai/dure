// The Ports dialog's wiring: the Host's listening ports, read when the
// dialog opens and on refresh, and this computer's forwards to them, read
// again every few seconds so a forward's failure shows while it is open.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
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
	type RemoteListeningPortV1,
	type RemotePortForwardV1,
	type RemotePortRow,
	remotePortRows,
} from "@/lib/ssh/remotePorts";
import { useStore } from "@/store";

/** How often an open dialog reads the forwards again. Local and cheap: it
 *  asks this app, not the Host. */
const FORWARDS_POLL_MS = 3_000;

export type RemotePortsListing =
	| { readonly status: "loading" }
	| {
			readonly status: "ready";
			readonly ports: readonly RemoteListeningPortV1[];
	  }
	| { readonly status: "failed"; readonly error: string };

export function useRemotePorts(hostId: string) {
	const [listing, setListing] = useState<RemotePortsListing>({
		status: "loading",
	});
	const [refreshing, setRefreshing] = useState(false);
	const [forwards, setForwards] = useState<RemotePortForwardV1[]>([]);
	/** Ports with a Forward or Stop under way, and why the last one failed. */
	const [busy, setBusy] = useState<ReadonlySet<number>>(new Set());
	const [actionErrors, setActionErrors] = useState<
		ReadonlyMap<number, RemotePortActionError>
	>(new Map());
	const listed = useRef(0);

	const target = useCallback(
		() => prepareTrustedSshTarget(useStore.getState().sshHosts, hostId),
		[hostId],
	);

	const readForwards = useCallback(async () => {
		try {
			setForwards(await remotePortForwards(hostId));
		} catch {
			// The rows keep the forwards last read; the next read tries again.
		}
	}, [hostId]);

	const refresh = useCallback(async () => {
		const asked = ++listed.current;
		setRefreshing(true);
		// A kept forward the launch could not open opens with the listing,
		// whose own failure then says why.
		await reopenSavedPortForwards(hostId).catch((error) =>
			console.error("[remote port forwards]", error),
		);
		try {
			const receipt = await listRemotePorts(await target());
			if (asked === listed.current) {
				setListing({ status: "ready", ports: receipt.ports });
			}
		} catch (error) {
			if (asked === listed.current) {
				setListing({ status: "failed", error: errorMessage(error) });
			}
		} finally {
			if (asked === listed.current) setRefreshing(false);
		}
		await readForwards();
	}, [hostId, readForwards, target]);

	useEffect(() => {
		void refresh();
		const poll = setInterval(() => void readForwards(), FORWARDS_POLL_MS);
		return () => {
			listed.current += 1;
			clearInterval(poll);
		};
	}, [readForwards, refresh]);

	const act = async (
		port: number,
		failedKey: RemotePortActionError["key"],
		action: () => Promise<unknown>,
	) => {
		setBusy((current) => new Set(current).add(port));
		setActionErrors((current) => without(current, port));
		try {
			await action();
		} catch (error) {
			setActionErrors((current) =>
				new Map(current).set(port, {
					key: failedKey,
					message: errorMessage(error),
				}),
			);
		} finally {
			setBusy((current) => {
				const next = new Set(current);
				next.delete(port);
				return next;
			});
			await readForwards();
		}
	};

	const rows = useMemo(
		() =>
			remotePortRows(listing.status === "ready" ? listing.ports : [], forwards),
		[listing, forwards],
	);

	return {
		listing,
		refreshing,
		rows,
		busy,
		actionErrors,
		refresh,
		forward: (row: RemotePortRow) =>
			act(row.port, "ssh.ports.forwardFailed", () =>
				forwardRemotePort(hostId, {
					remotePort: row.port,
					remoteAddress: row.forwardAddress,
				}),
			),
		stop: (row: RemotePortRow) =>
			act(row.port, "ssh.ports.stopFailed", () =>
				stopRemotePortForward(hostId, row.port),
			),
	};
}

/** Why a Forward or Stop failed: the sentence and the app's words in it. */
export interface RemotePortActionError {
	readonly key: "ssh.ports.forwardFailed" | "ssh.ports.stopFailed";
	readonly message: string;
}

function without(
	errors: ReadonlyMap<number, RemotePortActionError>,
	port: number,
) {
	if (!errors.has(port)) return errors;
	const next = new Map(errors);
	next.delete(port);
	return next;
}

/** Whether this app forwards a Host's ports; false until it has said. */
export function useRemotePortsSupported(): boolean {
	const [supported, setSupported] = useState(false);
	useEffect(() => {
		let current = true;
		const answer = (supported: boolean) => {
			if (current) setSupported(supported);
		};
		remotePortsSupported().then(answer, () => answer(false));
		return () => {
			current = false;
		};
	}, []);
	return supported;
}
