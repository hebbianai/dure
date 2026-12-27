// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SshHostConfig } from "@/types";

const backend = vi.hoisted(() => ({
	supports: vi.fn(async (_feature: string) => true),
	keyCheck: vi.fn(async (_opts: unknown): Promise<unknown> => ({ state: "known" })),
	trustedKeys: vi.fn(async (_opts: unknown): Promise<unknown> => ({ state: "trusted", keys: [] })),
	given: vi.fn(async (_opts: unknown, _fingerprint: string): Promise<unknown> => ({ state: "known" })),
	forget: vi.fn(async (_hostId: string, _removed: boolean) => 1),
	answer: vi.fn(async (_question: unknown, _fingerprint: string, _accept: boolean): Promise<unknown> => ({ outcome: "declined" })),
	accepted: vi.fn(async (): Promise<unknown[]> => []),
	asks: vi.fn(async (): Promise<unknown[]> => []),
}));
const trust = vi.hoisted(() => ({
	listeners: new Set<() => void>(),
	refuse: false,
	change() {
		for (const listener of trust.listeners) listener();
	},
}));
vi.mock("./dureAcceptedKeys", async (original) => ({
	...(await original<typeof import("./dureAcceptedKeys")>()),
	onSshKeyTrustChanged: async (listener: () => void) => {
		if (trust.refuse) throw new Error("no event channel");
		trust.listeners.add(listener);
		return () => trust.listeners.delete(listener);
	},
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: backend.supports,
	sshHostKeyCheck: backend.keyCheck,
	sshHostTrustedKeys: backend.trustedKeys,
	sshHostKeyGiven: backend.given,
	sshHostKeysForget: backend.forget,
	sshHostKeyAnswer: backend.answer,
	sshDureAcceptedKeys: backend.accepted,
	sshHostKeyAsks: backend.asks,
}));

const {
	answerSshHostKeyAsk,
	askOnSshKeyCard,
	sshHostKeyCheckOf,
	sshHostUnreached,
	sshHostTrustedKeysOf,
	sshKeyCardAnswered,
	takeBackSshHostKeys,
} = await import("./sshHostTrust");
const { forgetSshKeyCardState, useSshKeyCardInFront } = await import("./sshKeyCardState");

const host: SshHostConfig = {
	id: "host-vm1",
	name: "VM",
	host: "vm.example.test",
	port: 2222,
	user: "dure",
	auth: "password",
	secretId: "secret-not-for-a-key-check",
	password: "legacy-password",
	sshConfigAlias: "vm",
	knownHostsName: "vm-trust",
	followsSshConfig: true,
};

describe("taking back a Host's keys", () => {
	beforeEach(() => backend.forget.mockClear());

	it("asks an app that keeps keys of its own, and says whether the Host was removed", async () => {
		backend.supports.mockImplementation(async (feature) => feature === "ssh.host-accepted-keys-v1");
		await expect(takeBackSshHostKeys("host-vm1", { removed: true })).resolves.toBe(1);
		expect(backend.forget).toHaveBeenLastCalledWith("host-vm1", true);
		await takeBackSshHostKeys("host-vm1", { removed: false });
		expect(backend.forget).toHaveBeenLastCalledWith("host-vm1", false);
	});

	it("has nothing to take back from an app that keeps none", async () => {
		backend.supports.mockImplementation(async (feature) => feature !== "ssh.host-accepted-keys-v1");
		await expect(takeBackSshHostKeys("host-vm1", { removed: true })).resolves.toBe(0);
		expect(backend.forget).not.toHaveBeenCalled();
	});
});

describe("questions about a Host's key", () => {
	beforeEach(() => {
		backend.supports.mockClear().mockResolvedValue(true);
		backend.keyCheck.mockClear();
		backend.trustedKeys.mockClear();
		backend.given.mockClear();
	});

	it("go where the Host's connections go, with nothing it logs in with", async () => {
		await sshHostKeyCheckOf({ ...host, keyPath: "~/.ssh/id_vm" });
		await sshHostTrustedKeysOf(host);
		await answerSshHostKeyAsk(host, `SHA256:${"k".repeat(43)}`, false);

		for (const ask of [backend.keyCheck, backend.trustedKeys, backend.answer]) {
			const [question] = ask.mock.calls[0];
			// The app refuses any other field. The Host's ID names the card
			// that asks about an unknown key.
			expect(question).toEqual({
				host: "vm.example.test",
				port: 2222,
				user: "dure",
				auth: "password",
				sshConfigAlias: "vm",
				knownHostsName: "vm-trust",
				hostId: "host-vm1",
			});
		}
		expect(backend.answer).toHaveBeenCalledWith(expect.anything(), `SHA256:${"k".repeat(43)}`, false);
		expect(backend.supports).toHaveBeenCalledWith("ssh.host-trust-v1");
	});

	it("get no answer from an app backend that can't give one", async () => {
		backend.supports.mockResolvedValue(false);

		await expect(sshHostKeyCheckOf(host)).resolves.toBeUndefined();
		await expect(sshHostTrustedKeysOf(host)).resolves.toBeUndefined();
		expect(backend.keyCheck).not.toHaveBeenCalled();
		expect(backend.trustedKeys).not.toHaveBeenCalled();
	});

	it("report a key check that failed as unchecked, with why", async () => {
		backend.keyCheck.mockRejectedValueOnce(new Error("ssh_host_key_check_task_failed: gone"));

		await expect(sshHostKeyCheckOf(host)).resolves.toEqual({
			state: "unchecked",
			advice: "Dure could not check this Host's key.",
			detail: "ssh_host_key_check_task_failed: gone",
		});
	});

	it.each([
		[true, { state: "unchecked", advice: "a", detail: null, unreached: true }],
		[false, { state: "unchecked", advice: "a", detail: "the route stopped" }],
		[false, { state: "known", fingerprint: "SHA256:k", keyType: "ssh-ed25519" }],
		[false, { state: "unknown", fingerprint: "SHA256:k", keyType: "ssh-ed25519" }],
		[false, { state: "changed", fingerprint: "SHA256:k", keyType: "ssh-ed25519" }],
	])("say a Host is unreached (%s) by what the check typed: %o", async (unreached, check) => {
		backend.keyCheck.mockResolvedValueOnce(check);
		await expect(sshHostUnreached(host)).resolves.toBe(unreached);
		// Without the Host's ID, so that an unknown key raises no card.
		expect(backend.keyCheck).toHaveBeenLastCalledWith(
			expect.objectContaining({ host: "vm.example.test", hostId: undefined }),
		);
	});

	it("say no Host is unreached that this app can't check", async () => {
		backend.keyCheck.mockRejectedValueOnce(new Error("could not be reached"));
		await expect(sshHostUnreached(host)).resolves.toBe(false);
		backend.supports.mockResolvedValue(false);
		await expect(sshHostUnreached(host)).resolves.toBe(false);
	});

	it("take a fingerprint only from an app that can, never checking without it", async () => {
		const fingerprint = `SHA256:${"k".repeat(43)}`;
		await sshHostKeyCheckOf(host, fingerprint);
		expect(backend.given).toHaveBeenCalledWith(
			expect.objectContaining({ host: "vm.example.test", hostId: "host-vm1" }),
			fingerprint,
		);
		expect(backend.keyCheck).not.toHaveBeenCalled();

		backend.supports.mockImplementation(async (feature) => feature !== "ssh.host-given-key-v1");
		await expect(sshHostKeyCheckOf(host, fingerprint)).rejects.toMatchObject({
			code: "ssh_host_fingerprint_unsupported",
		});
		expect(backend.keyCheck).not.toHaveBeenCalled();
	});

	it("report a fingerprint check that failed as one that trusted nothing", async () => {
		const fingerprint = `SHA256:${"k".repeat(43)}`;
		backend.given.mockRejectedValueOnce(new Error("ssh_host_key_given_task_failed: gone"));
		await expect(sshHostKeyCheckOf(host, fingerprint)).resolves.toEqual({
			state: "unchecked",
			advice: "Dure could not check this Host's key.",
			detail: "ssh_host_key_given_task_failed: gone",
			given: {
				fingerprint,
				outcome: "refused",
				advice: "Dure could not check this Host's key, so nothing was trusted.",
			},
		});
	});
});

describe("asking about a refused Host's key on a card", () => {
	beforeEach(() => {
		backend.supports.mockImplementation(async () => true);
		forgetSshKeyCardState();
	});

	it("checks the key, and brings the card that waits for it to the front", async () => {
		const { renderHook } = await import("@testing-library/react");
		const front = renderHook(() => useSshKeyCardInFront());
		const shown = { state: "unknown", fingerprint: `SHA256:${"u".repeat(43)}`, keyType: "ssh-ed25519", advice: "a" };
		backend.keyCheck.mockResolvedValueOnce({ ...shown, ask: { state: "declined", since: "2026-12-15T04:00:00Z" } });
		await expect(askOnSshKeyCard(host)).resolves.toEqual({ state: "declined" });
		backend.keyCheck.mockResolvedValueOnce(shown);
		await expect(askOnSshKeyCard(host)).resolves.toEqual({ state: "otherwise" });
		front.rerender();
		expect(front.result.current).toBeUndefined();
		backend.keyCheck.mockResolvedValueOnce({ ...shown, ask: { state: "waiting", since: "2026-12-15T04:00:00Z" } });
		await expect(askOnSshKeyCard(host)).resolves.toEqual({
			state: "waiting",
			fingerprint: shown.fingerprint,
		});
		front.rerender();
		expect(front.result.current).toEqual({ hostId: "host-vm1", fingerprint: shown.fingerprint });
		// Nothing logs in: the check carries no password or secret.
		expect(JSON.stringify(backend.keyCheck.mock.lastCall)).not.toMatch(/legacy-password|secret-not-for-a-key-check/);
		for (const [check, offer] of [
			[{ state: "known", fingerprint: shown.fingerprint, keyType: "ssh-ed25519" }, "trusted"],
			[{ state: "changed", fingerprint: shown.fingerprint, keyType: "ssh-ed25519", advice: "c" }, "otherwise"],
			[{ state: "unchecked", advice: "u", detail: null }, "unread"],
		] as const) {
			backend.keyCheck.mockResolvedValueOnce(check);
			await expect(askOnSshKeyCard(host)).resolves.toEqual({ state: offer });
		}
		forgetSshKeyCardState();
	});
});

describe("waiting for the person's answer on a key card", () => {
	const fingerprint = `SHA256:${"w".repeat(43)}`;
	const waiting = { hostId: "host-vm1", fingerprint, state: "waiting" };
	const accepted = { hostId: "host-vm1", fingerprint };
	/** Settles `answer` as far as the reads it started let it. */
	const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

	beforeEach(() => {
		trust.listeners.clear();
		backend.accepted.mockReset().mockResolvedValue([]);
		backend.asks.mockReset().mockResolvedValue([waiting]);
	});

	it("waits while the card asks, and is accepted once Dure trusts that key for the Host", async () => {
		let answer: string | undefined;
		void sshKeyCardAnswered("host-vm1", fingerprint).then((value) => {
			answer = value;
		});
		await settle();
		expect(answer).toBeUndefined();
		// Another Host's key, or another key, settles nothing.
		backend.accepted.mockResolvedValue([
			{ ...accepted, hostId: "host-other" },
			{ ...accepted, fingerprint: `SHA256:${"x".repeat(43)}` },
		]);
		trust.change();
		await settle();
		expect(answer).toBeUndefined();
		backend.accepted.mockResolvedValue([accepted]);
		backend.asks.mockResolvedValue([]);
		trust.change();
		await settle();
		expect(answer).toBe("accepted");
		// It stops listening once it settled.
		expect(trust.listeners.size).toBe(0);
	});

	it("is declined once no card asks about the key and Dure still doesn't trust it", async () => {
		let answer: string | undefined;
		void sshKeyCardAnswered("host-vm1", fingerprint).then((value) => {
			answer = value;
		});
		await settle();
		backend.asks.mockResolvedValue([{ ...waiting, state: "declined" }]);
		trust.change();
		await settle();
		expect(answer).toBe("declined");
		expect(trust.listeners.size).toBe(0);
	});

	it("sees an answer given before it listened, and waits on past a read that failed", async () => {
		backend.accepted.mockRejectedValueOnce(new Error("backend gone"));
		let answer: string | undefined;
		void sshKeyCardAnswered("host-vm1", fingerprint).then((value) => {
			answer = value;
		});
		await settle();
		expect(answer).toBeUndefined();
		backend.accepted.mockResolvedValue([accepted]);
		trust.change();
		await settle();
		expect(answer).toBe("accepted");

		await expect(sshKeyCardAnswered("host-vm1", fingerprint)).resolves.toBe("accepted");
	});

	it("fails when it can't hear key trust change, rather than wait forever", async () => {
		trust.refuse = true;
		try {
			await expect(sshKeyCardAnswered("host-vm1", fingerprint)).rejects.toThrow(
				"no event channel",
			);
		} finally {
			trust.refuse = false;
		}
	});
});
