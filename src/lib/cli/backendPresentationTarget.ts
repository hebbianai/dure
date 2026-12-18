import { isDureSshHostIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { isRecord } from "@/lib/payloadGuards";
import type { SshHostConfig } from "@/types";

const SAFE_TOKEN = /^[A-Za-z0-9][A-Za-z0-9._:+-]{0,511}$/;
/** A login name may also start with an underscore. */
const SSH_USER = /^[A-Za-z0-9_][A-Za-z0-9._:+-]{0,511}$/;

export interface SshBackendPresentationTarget {
	source: "ssh";
	/** The backend profile's ID. */
	hostId: string;
	/** The registered SSH Host the profile is the backend of, by its link
	 * (`backend-hosts.json`); absent for a profile linked to none, and from a
	 * CLI that doesn't send it. */
	appHostId?: string;
	remote: { host: string; port: number; user: string };
}

export type BackendPresentationTarget =
	| { source: "local"; hostId: "local" }
	| SshBackendPresentationTarget;

/** The keys of a request that name its execution target, as
 * `parseBackendPresentationTarget` reads them. */
export const BACKEND_PRESENTATION_TARGET_KEYS = [
	"source",
	"hostId",
	"appHostId",
	"remote",
] as const;

type PresentationTargetFailure = (code: string, message: string) => never;

function token(
	value: unknown,
	label: string,
	fail: PresentationTargetFailure,
	pattern = SAFE_TOKEN,
): string {
	if (typeof value !== "string" || !pattern.test(value)) {
		fail("invalid_request", `${label} is invalid`);
	}
	return value;
}

/** Parses the transport coordinates supplied by a backend profile once at
 * the app-control boundary. Downstream presentation code receives only this
 * normalized execution target. */
export function parseBackendPresentationTarget(
	value: {
		source?: unknown;
		hostId?: unknown;
		appHostId?: unknown;
		remote?: unknown;
	},
	fail: PresentationTargetFailure,
): BackendPresentationTarget {
	if (value.source === "local") {
		if (
			value.hostId !== "local" ||
			value.appHostId !== undefined ||
			value.remote !== undefined
		) {
			fail("invalid_request", "backend source identity is inconsistent");
		}
		return { source: "local", hostId: "local" };
	}
	if (value.source !== "ssh" || value.hostId === "local") {
		fail("invalid_request", "backend source identity is inconsistent");
	}
	if (!isRecord(value.remote)) {
		fail("invalid_request", "remote backend identity is invalid");
	}
	const port = value.remote.port;
	if (!Number.isInteger(port) || Number(port) < 1 || Number(port) > 65_535) {
		fail("invalid_request", "remote.port is invalid");
	}
	if (value.appHostId !== undefined && !isDureSshHostIdV1(value.appHostId)) {
		fail("invalid_request", "appHostId is invalid");
	}
	return {
		source: "ssh",
		hostId: token(value.hostId, "hostId", fail),
		...(value.appHostId === undefined ? {} : { appHostId: value.appHostId }),
		remote: {
			host: token(value.remote.host, "remote.host", fail),
			port: Number(port),
			user: token(value.remote.user, "remote.user", fail, SSH_USER),
		},
	};
}

/** Whether `target`'s backend is reached at `host`'s address. */
export function reachesSshHost(
	target: BackendPresentationTarget,
	host: SshHostConfig,
): boolean {
	return (
		target.source === "ssh" &&
		host.host === target.remote.host &&
		host.port === target.remote.port &&
		host.user === target.remote.user
	);
}

/** Resolves backend transport coordinates to exactly one registered SSH host:
 * of the Hosts at that address, the one the backend is linked to
 * (`appHostId`), which tells two of them apart. A link to a Host that is gone
 * or has another address now says nothing: only a unique coordinate match
 * counts then, never one of two. Without a link, an exact id may also be used
 * when its coordinates still agree. */
export function resolveBackendPresentationSshHost(
	target: SshBackendPresentationTarget,
	hosts: readonly SshHostConfig[],
	fail: PresentationTargetFailure,
): SshHostConfig {
	const matches = hosts.filter((host) => reachesSshHost(target, host));
	const linked = matches.find((host) => host.id === target.appHostId);
	if (linked) return linked;
	const byId =
		target.appHostId === undefined
			? hosts.find((host) => host.id === target.hostId)
			: undefined;
	if (byId) {
		if (!reachesSshHost(target, byId)) {
			fail(
				"client_backend_host_mismatch",
				"backend profile and registered SSH host disagree",
			);
		}
		return byId;
	}
	if (matches.length !== 1) {
		fail(
			matches.length === 0
				? "client_backend_host_unmapped"
				: "client_backend_host_ambiguous",
			"backend profile does not map to one registered SSH host",
		);
	}
	return matches[0];
}

/** The registered SSH Host a backend's runs are shown on; undefined for this
 * computer's backend. */
export function presentationSshHostId(
	target: BackendPresentationTarget,
	hosts: readonly SshHostConfig[],
	fail: PresentationTargetFailure,
): string | undefined {
	return target.source === "ssh"
		? resolveBackendPresentationSshHost(target, hosts, fail).id
		: undefined;
}
