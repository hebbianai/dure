import { describe, expect, it } from "vitest";
import { parseTrustedSshTargetV1 } from "./trustedSshTarget";

const target = {
	schemaVersion: 1,
	hostId: "host-1",
	host: "10.0.0.5",
	port: 22,
	user: "developer",
	auth: "key",
	keyPath: "~/.ssh/id_ed25519",
	hostKeyFingerprints: ["SHA256:abcdefghijklmnop"],
	sshConfigAlias: "db-via-bastion",
	knownHostsName: "db-trust",
	routeDigest: "route.files",
} as const;

describe("parseTrustedSshTargetV1", () => {
	it("reads a target back with the route it was reached by", () => {
		expect(parseTrustedSshTargetV1(JSON.parse(JSON.stringify(target)))).toEqual(
			target,
		);
		const {
			sshConfigAlias: _alias,
			knownHostsName: _name,
			routeDigest: _route,
			...direct
		} = target;
		expect(parseTrustedSshTargetV1(direct)).toEqual(direct);
	});

	it("refuses a target it cannot connect to exactly", () => {
		for (const invalid of [
			{ ...target, schemaVersion: 2 },
			{ ...target, port: 0 },
			{ ...target, auth: "agent" },
			{ ...target, hostKeyFingerprints: [] },
			{ ...target, sshConfigAlias: "" },
			{ ...target, knownHostsName: 1 },
			{ ...target, routeDigest: "" },
			{ ...target, proxyJump: "bastion" },
			null,
		]) {
			expect(parseTrustedSshTargetV1(invalid)).toBeUndefined();
		}
	});
});
