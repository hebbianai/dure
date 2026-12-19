import { describe, expect, it } from "vitest";
import type { SshAcceptedKey } from "@/lib/ipc";
import {
	acceptedKeysByHost,
	acceptedOn,
	acceptedViaKey,
} from "@/lib/ssh/dureAcceptedKeys";

const key = (hostId: string, fingerprint: string): SshAcceptedKey => ({
	name: "db.example",
	keyType: "ssh-ed25519",
	fingerprint,
	via: "fingerprint",
	at: "2026-12-14T10:00:00Z",
	hostId,
	pinnedByProfiles: [],
	onlyKeyOfProfiles: [],
});

describe("keys accepted in Dure", () => {
	it("are listed under the Host each was accepted for", () => {
		const byHost = acceptedKeysByHost([
			key("host-1", "SHA256:a"),
			key("host-2", "SHA256:b"),
			key("host-1", "SHA256:c"),
		]);
		expect(byHost.get("host-1")?.map((k) => k.fingerprint)).toEqual([
			"SHA256:a",
			"SHA256:c",
		]);
		expect(byHost.get("host-2")?.length).toBe(1);
		expect(byHost.has("host-3")).toBe(false);
	});

	it("say how and when they were accepted", () => {
		expect(acceptedViaKey("fingerprint")).toBe("ssh.acceptedKey.viaCli");
		expect(acceptedViaKey("card")).toBe("ssh.acceptedKey.viaDure");
		expect(acceptedOn("2026-12-14T10:00:00Z")).toMatch(/2026/);
		expect(acceptedOn("t")).toBeNull();
	});
});
