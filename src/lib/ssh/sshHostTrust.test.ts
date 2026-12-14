import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SshHostConfig } from "@/types";

const backend = vi.hoisted(() => ({
	supports: vi.fn(async (_feature: string) => true),
	keyCheck: vi.fn(async (_opts: unknown): Promise<unknown> => ({ state: "known" })),
	trustedKeys: vi.fn(async (_opts: unknown): Promise<unknown> => ({ state: "trusted", keys: [] })),
	given: vi.fn(async (_opts: unknown, _fingerprint: string): Promise<unknown> => ({ state: "known" })),
	forget: vi.fn(async (_hostId: string, _removed: boolean) => 1),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: backend.supports,
	sshHostKeyCheck: backend.keyCheck,
	sshHostTrustedKeys: backend.trustedKeys,
	sshHostKeyGiven: backend.given,
	sshHostKeysForget: backend.forget,
}));

const { sshHostKeyCheckOf, sshHostTrustedKeysOf, takeBackSshHostKeys } = await import(
	"./sshHostTrust"
);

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

		for (const ask of [backend.keyCheck, backend.trustedKeys]) {
			const [question] = ask.mock.calls[0];
			// The app refuses any other field.
			expect(question).toEqual({
				host: "vm.example.test",
				port: 2222,
				user: "dure",
				auth: "password",
				sshConfigAlias: "vm",
				knownHostsName: "vm-trust",
			});
		}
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
