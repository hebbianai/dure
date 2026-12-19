import { describe, expect, it } from "vitest";
import type { SshKeyAsk } from "@/lib/ipc";
import {
	dialledAddress,
	filedElsewhere,
	hostKeyMarkState,
	keyAsksByHost,
	hostsFiledUnder,
	keyAskWarns,
	waitingKeyAsks,
	withCardInFront,
} from "@/lib/ssh/sshKeyAsks";

const ask = (overrides: Partial<SshKeyAsk>): SshKeyAsk => ({
	name: "[db.example]:2222",
	hostId: "host-1",
	keyType: "ssh-ed25519",
	fingerprint: "SHA256:a",
	state: "waiting",
	since: "2026-12-14T10:00:00Z",
	earlier: [],
	replaces: [],
	changedBefore: [],
	...overrides,
});

describe("keys waiting for the person", () => {
	it("stand on the corner one at a time, oldest first, only for Hosts the app lists", () => {
		const asks = [
			ask({ hostId: "host-2", since: "2026-12-14T10:05:00Z" }),
			ask({ hostId: "host-1", since: "2026-12-14T10:01:00Z" }),
			ask({ hostId: "host-3", state: "declined" }),
			ask({ hostId: "host-gone" }),
		];
		const waiting = waitingKeyAsks(asks, new Set(["host-1", "host-2", "host-3"]));
		expect(waiting.map((waits) => waits.hostId)).toEqual(["host-1", "host-2"]);
	});

	it("show on their Host's row, a waiting one before a declined one", () => {
		const byHost = keyAsksByHost([
			ask({ name: "old", state: "declined", since: "2026-12-14T11:00:00Z" }),
			ask({ name: "new", state: "waiting", since: "2026-12-14T10:00:00Z" }),
			ask({ hostId: "host-2", name: "a", state: "declined", since: "2026-12-14T09:00:00Z" }),
			ask({ hostId: "host-2", name: "b", state: "declined", since: "2026-12-14T12:00:00Z" }),
		]);
		expect(byHost.get("host-1")?.name).toBe("new");
		expect(byHost.get("host-2")?.name).toBe("b");
	});

	it("take a second press where the card names an earlier key or one it replaces", () => {
		expect(keyAskWarns(ask({}))).toBe(false);
		expect(keyAskWarns(ask({ earlier: [{ fingerprint: "SHA256:b", how: "shown" }] }))).toBe(true);
		expect(keyAskWarns(ask({ earlier: [{ fingerprint: "SHA256:g", how: "given" }] }))).toBe(true);
		expect(keyAskWarns(ask({ replaces: ["SHA256:old"] }))).toBe(true);
		expect(keyAskWarns(ask({ changedBefore: ["SHA256:a"] }))).toBe(true);
	});
});

describe("a Host's one key mark", () => {
	it("shows a waiting key first, then an accepted one, then a declined one", () => {
		const accepted = [{ name: "db", keyType: "ssh-ed25519", fingerprint: "SHA256:k", via: "app", at: "t", hostId: "host-1", pinnedByProfiles: [], onlyKeyOfProfiles: [] }];
		expect(hostKeyMarkState(accepted, ask({}))).toEqual({ kind: "waiting", ask: ask({}) });
		expect(hostKeyMarkState(accepted, ask({ state: "declined" }))).toEqual({ kind: "accepted", keys: accepted });
		expect(hostKeyMarkState([], ask({ state: "declined" }))).toEqual({ kind: "declined", ask: ask({ state: "declined" }) });
		expect(hostKeyMarkState(undefined, undefined)).toBeUndefined();
		expect(hostKeyMarkState([], undefined)).toBeUndefined();
	});
});

describe("the card's address", () => {
	it("is the one Dure dials, with the port only where it is not 22", () => {
		expect(dialledAddress({ user: "dev", host: "db.example", port: 22 })).toBe("dev@db.example");
		expect(dialledAddress({ user: "dev", host: "db.example", port: 2222 })).toBe("dev@db.example:2222");
		expect(dialledAddress({ user: "dev", host: "fd00::1", port: 2222 })).toBe("dev@[fd00::1]:2222");
	});

	it("names the known_hosts name only where it says more than the address", () => {
		expect(filedElsewhere("db.example", { host: "db.example", port: 22 })).toBe(false);
		expect(filedElsewhere("[DB.example]:2222", { host: "db.example", port: 2222 })).toBe(false);
		expect(filedElsewhere("db-key-alias", { host: "db.example", port: 22 })).toBe(true);
	});
});

describe("the card in front and the Host a refusal names", () => {
	it("puts the card the person brought forward first, and keeps the rest in order", () => {
		const [one, two, three] = ["host-1", "host-2", "host-3"].map((hostId) => ask({ hostId }));
		const waiting = [one, two, three];
		const card = ({ hostId, fingerprint }: SshKeyAsk) => ({ hostId, fingerprint });
		expect(withCardInFront(waiting, card(three))).toEqual([three, one, two]);
		expect(withCardInFront(waiting, card(one))).toBe(waiting);
		// A card no longer waiting, or a later key of that Host, waits its
		// turn.
		expect(withCardInFront(waiting, { hostId: "host-gone", fingerprint: "SHA256:a" })).toBe(waiting);
		expect(withCardInFront(waiting, { ...card(three), fingerprint: "SHA256:later" })).toBe(waiting);
		expect(withCardInFront(waiting, undefined)).toBe(waiting);
	});

	it("finds a Host by the name its alias saved, else by its address, whatever the case", () => {
		const hosts = [
			{ id: "plain", host: "db.example", port: 22 },
			{ id: "port", host: "db.example", port: 2222 },
			{ id: "alias", host: "10.0.0.5", port: 22, knownHostsName: "build-key" },
		];
		const ids = (name: string) => hostsFiledUnder(hosts, name).map((host) => host.id);
		expect(ids("DB.example")).toEqual(["plain"]);
		expect(ids("[db.example]:2222")).toEqual(["port"]);
		expect(ids("build-key")).toEqual(["alias"]);
		// The alias's name takes the address's place, as HostKeyAlias does.
		expect(ids("10.0.0.5")).toEqual([]);
		expect(ids("[db.example]:22")).toEqual([]);
	});
});
