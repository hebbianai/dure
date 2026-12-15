// ipc/remotePorts — a Host's own listening ports, and this computer's
// forwards to them (#1944). The app keeps them open while it runs;
// `remotePortForwardLifecycle.ts` keeps them across launches.
import { invoke } from "@tauri-apps/api/core";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc/core";
import {
	parseRemotePortForward,
	parseRemotePortsReceipt,
	type RemoteListeningPortV1,
	type RemotePortForwardV1,
	type RemotePortsReceiptV1,
} from "@/lib/ssh/remotePorts";
import type { TrustedSshTargetV1 } from "@/lib/ssh/trustedSshTarget";

/** Whether this app lists a Host's ports and forwards them. */
export const remotePortsSupported = () =>
	backendSupports(BACKEND_FEATURES.sshPortForward);

const request = ({
	schemaVersion: _schemaVersion,
	...target
}: TrustedSshTargetV1) => target;

export async function listRemotePorts(
	target: TrustedSshTargetV1,
): Promise<RemotePortsReceiptV1> {
	const receipt = parseRemotePortsReceipt(
		await invoke<unknown>("remote_ports_list", { request: request(target) }),
		target.hostId,
	);
	if (!receipt) throw new Error("remote_ports_receipt_invalid");
	return receipt;
}

export async function remotePortForwards(
	hostId: string,
): Promise<RemotePortForwardV1[]> {
	const forwards = await invoke<unknown>("remote_port_forwards", { hostId });
	if (!Array.isArray(forwards)) throw new Error("remote_port_forwards_invalid");
	return forwards.map((value) => {
		const forward = parseRemotePortForward(value, hostId);
		if (!forward) throw new Error("remote_port_forwards_invalid");
		return forward;
	});
}

/** Forwards a loopback port on this computer to `port` on the Host. */
export async function openRemotePortForward(
	target: TrustedSshTargetV1,
	port: Pick<RemoteListeningPortV1, "port" | "forwardAddress">,
): Promise<RemotePortForwardV1> {
	const forward = parseRemotePortForward(
		await invoke<unknown>("remote_port_forward_open", {
			request: {
				target: request(target),
				remotePort: port.port,
				remoteAddress: port.forwardAddress,
			},
		}),
		target.hostId,
	);
	if (!forward) throw new Error("remote_port_forward_invalid");
	return forward;
}

/** Closes the forward and every connection it carries. */
export const closeRemotePortForward = (hostId: string, remotePort: number) =>
	invoke<void>("remote_port_forward_close", {
		request: { hostId, remotePort },
	});

/** Closes every forward to the Host, as when the Host is removed. */
export async function closeRemotePortForwardsOf(hostId: string): Promise<void> {
	if (!(await remotePortsSupported())) return;
	for (const forward of await remotePortForwards(hostId)) {
		await closeRemotePortForward(hostId, forward.remotePort);
	}
}
