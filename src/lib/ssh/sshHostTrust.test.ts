import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SshHostConfig } from "@/types";

const backend = vi.hoisted(() => ({
	supports: vi.fn(async (_feature: string) => true),
	keyCheck: vi.fn(async (_opts: unknown): Promise<unknown> => ({ state: "known" })),
	trustedKeys: vi.fn(async (_opts: unknown): Promise<unknown> => ({ state: "trusted", keys: [] })),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: backend.supports,
	sshHostKeyCheck: backend.keyCheck,
	sshHostTrustedKeys: backend.trustedKeys,
}));

const { sshHostKeyCheckOf, sshHostTrustedKeysOf } = await import("./sshHostTrust");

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

describe("questions about a Host's key", () => {
	beforeEach(() => {
		backend.supports.mockClear().mockResolvedValue(true);
		backend.keyCheck.mockClear();
		backend.trustedKeys.mockClear();
	});

	it("go where the Host's connections go, without its secrets", async () => {
		await sshHostKeyCheckOf(host);
		await sshHostTrustedKeysOf(host);

		for (const ask of [backend.keyCheck, backend.trustedKeys]) {
			const [target] = ask.mock.calls[0];
			expect(target).toMatchObject({
				host: "vm.example.test",
				port: 2222,
				user: "dure",
				auth: "password",
				sshConfigAlias: "vm",
				knownHostsName: "vm-trust",
			});
			expect(JSON.stringify(target)).not.toContain("secret-not-for-a-key-check");
			expect(JSON.stringify(target)).not.toContain("legacy-password");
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
			advice: "ssh_host_key_check_task_failed: gone",
		});
	});
});
