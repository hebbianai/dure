import { hasOnlyKeys, isRecord, nonEmptyString } from "@/lib/payloadGuards";

/** A TCP port the Host user's own processes listen on. */
export interface RemoteListeningPortV1 {
	readonly port: number;
	readonly addresses: readonly string[];
	/** Where a forward to this port connects on the Host. */
	readonly forwardAddress: string;
	readonly process?: { readonly pid: number; readonly name: string };
}

export interface RemotePortsReceiptV1 {
	readonly schemaVersion: 1;
	readonly hostId: string;
	readonly ports: readonly RemoteListeningPortV1[];
}

/** A forward this computer keeps open to a port on the Host. */
export interface RemotePortForwardV1 {
	readonly hostId: string;
	readonly remotePort: number;
	readonly remoteAddress: string;
	/** The port on this computer's loopback. */
	readonly localPort: number;
	/** Why the last connection through it did not reach the Host. */
	readonly failure?: { readonly code: string; readonly message: string };
}

/** One row of a Host's Ports: a port listening there, a forward to one, or
 *  both. */
export interface RemotePortRow {
	readonly port: number;
	readonly processName?: string;
	/** Whether the Host's latest listing has it. A forward stays after its
	 *  server stops. */
	readonly listening: boolean;
	readonly forwardAddress: string;
	readonly forward?: RemotePortForwardV1;
}

export const isTcpPort = (value: unknown): value is number =>
	Number.isSafeInteger(value) && Number(value) >= 1 && Number(value) <= 65_535;

function parseListeningPort(value: unknown): RemoteListeningPortV1 | undefined {
	if (
		!isRecord(value) ||
		!hasOnlyKeys(value, ["port", "addresses", "forwardAddress", "process"]) ||
		!isTcpPort(value.port) ||
		!Array.isArray(value.addresses) ||
		!value.addresses.every(nonEmptyString) ||
		!nonEmptyString(value.forwardAddress)
	) {
		return undefined;
	}
	const process = value.process;
	if (
		process !== undefined &&
		(!isRecord(process) ||
			!hasOnlyKeys(process, ["pid", "name"]) ||
			!Number.isSafeInteger(process.pid) ||
			typeof process.name !== "string")
	) {
		return undefined;
	}
	return {
		port: value.port,
		addresses: [...value.addresses],
		forwardAddress: value.forwardAddress,
		...(process
			? { process: { pid: Number(process.pid), name: String(process.name) } }
			: {}),
	};
}

/** The app's answer for `hostId`'s ports, or undefined. */
export function parseRemotePortsReceipt(
	value: unknown,
	hostId: string,
): RemotePortsReceiptV1 | undefined {
	if (
		!isRecord(value) ||
		!hasOnlyKeys(value, ["schemaVersion", "hostId", "ports"]) ||
		value.schemaVersion !== 1 ||
		value.hostId !== hostId ||
		!Array.isArray(value.ports)
	) {
		return undefined;
	}
	const ports = value.ports.map(parseListeningPort);
	if (!ports.every((port) => port !== undefined)) return undefined;
	return { schemaVersion: 1, hostId, ports };
}

/** One of `hostId`'s forwards as the app reports it, or undefined. */
export function parseRemotePortForward(
	value: unknown,
	hostId: string,
): RemotePortForwardV1 | undefined {
	if (
		!isRecord(value) ||
		!hasOnlyKeys(value, [
			"hostId",
			"remotePort",
			"remoteAddress",
			"localPort",
			"failure",
		]) ||
		value.hostId !== hostId ||
		!isTcpPort(value.remotePort) ||
		!nonEmptyString(value.remoteAddress) ||
		!isTcpPort(value.localPort)
	) {
		return undefined;
	}
	const failure = value.failure;
	if (
		failure !== undefined &&
		(!isRecord(failure) ||
			!hasOnlyKeys(failure, ["code", "message"]) ||
			!nonEmptyString(failure.code) ||
			typeof failure.message !== "string")
	) {
		return undefined;
	}
	return {
		hostId,
		remotePort: value.remotePort,
		remoteAddress: value.remoteAddress,
		localPort: value.localPort,
		...(failure
			? {
					failure: {
						code: String(failure.code),
						message: String(failure.message),
					},
				}
			: {}),
	};
}

/** The Host's ports and this computer's forwards to them, by port. */
export function remotePortRows(
	ports: readonly RemoteListeningPortV1[],
	forwards: readonly RemotePortForwardV1[],
): RemotePortRow[] {
	const rows = new Map<number, RemotePortRow>();
	for (const listed of ports) {
		rows.set(listed.port, {
			port: listed.port,
			listening: true,
			forwardAddress: listed.forwardAddress,
			...(listed.process?.name ? { processName: listed.process.name } : {}),
		});
	}
	for (const forward of forwards) {
		const row = rows.get(forward.remotePort);
		rows.set(forward.remotePort, {
			...(row ?? {
				port: forward.remotePort,
				listening: false,
				forwardAddress: forward.remoteAddress,
			}),
			forward,
		});
	}
	return [...rows.values()].sort((left, right) => left.port - right.port);
}

/** Where a forward is opened on this computer. */
export const forwardedAddress = (forward: RemotePortForwardV1) =>
	`localhost:${forward.localPort}`;

/** Whether the forward landed on another number here than on the Host,
 *  because that one was taken. */
export const forwardMoved = (forward: RemotePortForwardV1) =>
	forward.localPort !== forward.remotePort;

export const forwardedUrl = (forward: RemotePortForwardV1) =>
	`http://${forwardedAddress(forward)}/`;

/** Where a forward of `remotePort` connects on the Host: where the Host
 *  user's own process listens on it, or where an open forward to it does.
 *  None for any other port, so only the person's own ports are forwarded. */
export function ownForwardAddress(
	remotePort: number,
	listed: readonly RemoteListeningPortV1[],
	forwards: readonly RemotePortForwardV1[],
): string | undefined {
	return (
		listed.find((port) => port.port === remotePort)?.forwardAddress ??
		forwards.find((forward) => forward.remotePort === remotePort)
			?.remoteAddress
	);
}

/** The TCP port an http(s) address names, or its scheme's own. */
export function addressPort(url: string): number | undefined {
	let address: URL;
	try {
		address = new URL(url);
	} catch {
		return undefined;
	}
	if (address.protocol !== "http:" && address.protocol !== "https:")
		return undefined;
	const port = address.port
		? Number(address.port)
		: address.protocol === "https:"
			? 443
			: 80;
	return isTcpPort(port) ? port : undefined;
}

/** The Host's page `url` as this computer opens it, through `forward`: the
 *  same page at the forward's port here. A loopback name stays, since the
 *  forward listens on this computer's loopback and a dev server may route by
 *  it; the address that means every interface becomes `localhost`. */
export function forwardedPageUrl(url: string, forward: RemotePortForwardV1): string {
	const page = new URL(url);
	if (page.hostname === "0.0.0.0" || page.hostname === "[::]")
		page.hostname = "localhost";
	page.port = String(forward.localPort);
	return page.href;
}

/** The app's words in a failure, without the code its commands put first
 *  (`hmux_ssh_unreachable: could not reach …`). */
export const failureWords = (error: string) =>
	error.replace(/^[a-z][a-z0-9_]*: /, "");

/** Why the last connection through a forward failed, as a translation key;
 *  `ssh.ports.failure.other` shows the app's own words. */
export function remotePortFailureKey(code: string): string {
	switch (code) {
		case "hmux_ssh_forward_unanswered":
			return "ssh.ports.failure.unanswered";
		case "hmux_ssh_forward_prohibited":
			return "ssh.ports.failure.prohibited";
		default:
			return "ssh.ports.failure.other";
	}
}
