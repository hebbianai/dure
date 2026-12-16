import { hasOnlyKeys, isRecord, nonEmptyString } from "@/lib/payloadGuards";
import type { SshHostConfig } from "@/types";

/** Immutable, host-key-pinned SSH authority shared by remote adapters. */
export interface TrustedSshTargetV1 {
	readonly schemaVersion: 1;
	readonly hostId: string;
	readonly host: string;
	readonly port: number;
	readonly user: string;
	readonly auth: SshHostConfig["auth"];
	readonly secretId?: string;
	readonly keyPath?: string;
	readonly hostKeyFingerprints: readonly string[];
	/** The SSH config alias whose ProxyJump or ProxyCommand route the
	 *  connection follows, for a Host registered from one. */
	readonly sshConfigAlias?: string;
	/** The known_hosts name of the machine it led to when the Host was saved. */
	readonly knownHostsName?: string;
	/** How the alias reached that machine then. */
	readonly routeDigest?: string;
}

const TARGET_KEYS = [
	"schemaVersion",
	"hostId",
	"host",
	"port",
	"user",
	"auth",
	"secretId",
	"keyPath",
	"hostKeyFingerprints",
	"sshConfigAlias",
	"knownHostsName",
	"routeDigest",
] as const satisfies readonly (keyof TrustedSshTargetV1)[];

const optionalText = (value: unknown): value is string | undefined =>
	value === undefined || nonEmptyString(value);

/** A target read back from persisted or broadcast JSON, or undefined. */
export function parseTrustedSshTargetV1(
	value: unknown,
): TrustedSshTargetV1 | undefined {
	if (!isRecord(value) || !hasOnlyKeys(value, TARGET_KEYS)) return undefined;
	const fingerprints = value.hostKeyFingerprints;
	if (
		value.schemaVersion !== 1 ||
		!nonEmptyString(value.hostId) ||
		!nonEmptyString(value.host) ||
		!Number.isSafeInteger(value.port) ||
		Number(value.port) < 1 ||
		Number(value.port) > 65_535 ||
		!nonEmptyString(value.user) ||
		(value.auth !== "auto" &&
			value.auth !== "password" &&
			value.auth !== "key") ||
		!optionalText(value.secretId) ||
		!optionalText(value.keyPath) ||
		!optionalText(value.sshConfigAlias) ||
		!optionalText(value.knownHostsName) ||
		!optionalText(value.routeDigest) ||
		!Array.isArray(fingerprints) ||
		fingerprints.length === 0 ||
		!fingerprints.every(nonEmptyString)
	) {
		return undefined;
	}
	return {
		schemaVersion: 1,
		hostId: value.hostId,
		host: value.host,
		port: Number(value.port),
		user: value.user,
		auth: value.auth,
		...(value.secretId ? { secretId: value.secretId } : {}),
		...(value.keyPath ? { keyPath: value.keyPath } : {}),
		hostKeyFingerprints: [...fingerprints],
		...(value.sshConfigAlias ? { sshConfigAlias: value.sshConfigAlias } : {}),
		...(value.knownHostsName ? { knownHostsName: value.knownHostsName } : {}),
		...(value.routeDigest ? { routeDigest: value.routeDigest } : {}),
	};
}
