import { hasOnlyKeys, isRecord, nonEmptyString } from "@/lib/payloadGuards";
import { isTcpPort, type RemotePortForwardV1 } from "@/lib/ssh/remotePorts";
import type { SshHostConfig } from "@/types";

/** A forward the person opened to a port on a Host. The app opens it again
 *  at every launch until they stop it. */
export interface SavedPortForwardV1 {
	readonly hostId: string;
	/** The Host's registration generation when the forward was kept. A Host
	 *  saved since with another address, login or route has another one, and
	 *  its forwards are dropped. Absent for a Host saved before generations. */
	readonly hostGeneration?: string;
	readonly remotePort: number;
	/** The address on the Host the forward connects to. */
	readonly remoteAddress: string;
}

/** Kept forwards, one entry per Host and port (`savedPortForwardKey`), so
 *  windows that change different ports at once keep both changes. */
export type SavedPortForwards = Readonly<Record<string, SavedPortForwardV1>>;

const savedPortForwardKey = (hostId: string, remotePort: number) =>
	`${hostId}:${remotePort}`;

const owns = (saved: SavedPortForwards, key: string) =>
	Object.getOwnPropertyDescriptor(saved, key) !== undefined;

function parseSavedForward(value: unknown): SavedPortForwardV1 | undefined {
	if (
		!isRecord(value) ||
		!hasOnlyKeys(value, [
			"hostId",
			"hostGeneration",
			"remotePort",
			"remoteAddress",
		]) ||
		!nonEmptyString(value.hostId) ||
		(value.hostGeneration !== undefined &&
			!nonEmptyString(value.hostGeneration)) ||
		!isTcpPort(value.remotePort) ||
		!nonEmptyString(value.remoteAddress)
	) {
		return undefined;
	}
	return {
		hostId: value.hostId,
		...(value.hostGeneration ? { hostGeneration: value.hostGeneration } : {}),
		remotePort: value.remotePort,
		remoteAddress: value.remoteAddress,
	};
}

/** Kept forwards as stored, for the Hosts in `hosts` as they are saved now:
 *  none for a Host removed or saved again since, and nothing malformed. */
export function normalizeSavedPortForwards(
	value: unknown,
	hosts: readonly SshHostConfig[],
): SavedPortForwards {
	if (!isRecord(value)) return {};
	// An empty generation is kept as none (`withSavedPortForward`).
	const generations = new Map(
		hosts.map((host) => [host.id, host.registrationGeneration || undefined]),
	);
	const saved: Record<string, SavedPortForwardV1> = {};
	for (const [key, entry] of Object.entries(value)) {
		const forward = parseSavedForward(entry);
		if (
			forward &&
			key === savedPortForwardKey(forward.hostId, forward.remotePort) &&
			generations.has(forward.hostId) &&
			generations.get(forward.hostId) === forward.hostGeneration
		) {
			saved[key] = forward;
		}
	}
	return saved;
}

/** The Host's kept forwards, by port. */
export function savedPortForwardsOf(
	saved: SavedPortForwards,
	hostId: string,
): SavedPortForwardV1[] {
	return Object.values(saved)
		.filter((forward) => forward.hostId === hostId)
		.sort((left, right) => left.remotePort - right.remotePort);
}

export const isPortForwardSaved = (
	saved: SavedPortForwards,
	hostId: string,
	remotePort: number,
) => owns(saved, savedPortForwardKey(hostId, remotePort));

/** `saved` with `forward` kept for `host` as it is saved now, in place of
 *  any other forward to that port. */
export function withSavedPortForward(
	saved: SavedPortForwards,
	host: Pick<SshHostConfig, "id" | "registrationGeneration">,
	forward: Pick<RemotePortForwardV1, "remotePort" | "remoteAddress">,
): SavedPortForwards {
	const key = savedPortForwardKey(host.id, forward.remotePort);
	const kept: SavedPortForwardV1 = {
		hostId: host.id,
		...(host.registrationGeneration
			? { hostGeneration: host.registrationGeneration }
			: {}),
		remotePort: forward.remotePort,
		remoteAddress: forward.remoteAddress,
	};
	const earlier = saved[key];
	if (
		earlier?.hostGeneration === kept.hostGeneration &&
		earlier?.remoteAddress === kept.remoteAddress
	) {
		return saved;
	}
	return { ...saved, [key]: kept };
}

/** `saved` without `hostId`'s forward to `remotePort`. */
export function withoutSavedPortForward(
	saved: SavedPortForwards,
	hostId: string,
	remotePort: number,
): SavedPortForwards {
	const key = savedPortForwardKey(hostId, remotePort);
	if (!owns(saved, key)) return saved;
	const { [key]: _forgotten, ...rest } = saved;
	return rest;
}

/** `saved` without any forward of the Hosts in `hostIds`. */
export function withoutHostsPortForwards(
	saved: SavedPortForwards,
	hostIds: readonly string[],
): SavedPortForwards {
	const gone = new Set(hostIds);
	const entries = Object.entries(saved);
	const rest = entries.filter(([, forward]) => !gone.has(forward.hostId));
	return rest.length === entries.length ? saved : Object.fromEntries(rest);
}
