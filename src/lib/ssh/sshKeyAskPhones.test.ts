import { describe, expect, it } from "vitest";
import type { SshKeyAsk } from "@/lib/ipc";
import { keyAskHostsForPhones } from "@/lib/ssh/sshKeyAskPhones";
import type { SshHostConfig } from "@/types";

const host = (id: string, name: string): SshHostConfig => ({
	id,
	name,
	host: `${id}.example`,
	port: 22,
	user: "dev",
	auth: "auto",
});

const ask = (hostId: string, since: string, state: SshKeyAsk["state"] = "waiting"): SshKeyAsk => ({
	name: `${hostId}.example`,
	hostId,
	keyType: "ssh-ed25519",
	fingerprint: `SHA256:${since.slice(-3)}${"k".repeat(40)}`,
	state,
	since,
	earlier: [],
	replaces: [],
	changedBefore: [],
});

describe("keyAskHostsForPhones", () => {
	it("describes each listed Host with a waiting key once, by its newest card's asker", () => {
		const askers = new Map([["2026-12-15T03:02:00Z", "builder"]]);
		const described = keyAskHostsForPhones(
			[
				ask("host-1", "2026-12-15T03:01:00Z"),
				ask("host-1", "2026-12-15T03:02:00Z"),
				ask("host-2", "2026-12-15T03:00:00Z", "declined"),
				ask("host-gone", "2026-12-15T03:03:00Z"),
				ask("host-3", "2026-12-15T02:59:00Z"),
			],
			[host("host-1", "Build box"), host("host-2", "Deploy box"), host("host-3", "Mirror")],
			(card) => askers.get(card.since),
		);
		expect(described).toEqual([
			{
				question: expect.objectContaining({ host: "host-1.example", hostId: "host-1" }),
				label: "Build box",
				askedBy: "builder",
			},
			{
				question: expect.objectContaining({ host: "host-3.example", hostId: "host-3" }),
				label: "Mirror",
			},
		]);
	});

	it("describes no more Hosts than the app takes, the newest first", () => {
		const hosts = Array.from({ length: 70 }, (_, n) => host(`host-${n}`, `Box ${n}`));
		const asks = hosts.map((listed, n) =>
			ask(listed.id, `2026-12-15T03:${String(n).padStart(2, "0")}:00Z`),
		);
		const described = keyAskHostsForPhones(asks, hosts, () => undefined);
		expect(described).toHaveLength(64);
		expect(described[0]?.label).toBe("Box 69");
	});

	it("carries nothing the Host logs in with", () => {
		const withSecrets = { ...host("host-1", "Build box"), auth: "password" as const, keyPath: "~/.ssh/id_ed25519", secretId: "secret-1" };
		const [described] = keyAskHostsForPhones([ask("host-1", "2026-12-15T03:01:00Z")], [withSecrets], () => undefined);
		expect(JSON.stringify(described)).not.toMatch(/id_ed25519|secret-1/);
	});
});
