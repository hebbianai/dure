import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	createSshHostDurably: vi.fn(),
	updateSshHostCredentialsDurably: vi.fn(),
	resolveSshConfigAlias: vi.fn(),
	saveFollowedSshHostAddress: vi.fn(),
}));

vi.mock("@/lib/ssh/sshConfigAliasRoute", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshConfigAliasRoute")>()),
	resolveSshConfigAlias: mocks.resolveSshConfigAlias,
}));

vi.mock("@/lib/ssh/sshCredentialLifecycle", () => ({
	createSshHostDurably: mocks.createSshHostDurably,
	saveFollowedSshHostAddress: mocks.saveFollowedSshHostAddress,
	updateSshHostCredentialsDurably: mocks.updateSshHostCredentialsDurably,
}));

import {
	refreshFollowedSshHosts,
	registerSshConfigHostDurably,
	sshConfigRouteAdoptionUpdate,
} from "@/lib/ssh/sshConfigRouteLifecycle";
import type { SshConfigHostDraft } from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

const draft: SshConfigHostDraft = {
	name: "gate",
	sshConfigAlias: "gate",
	followsSshConfig: true,
	host: "gate.example.test",
	port: 2202,
	user: "deploy",
	auth: "auto",
};

/** Where `ssh -G` says the alias leads. */
const address = { host: "gate.example.test", port: 2202, user: "deploy" };

const passwordHost: SshHostConfig = {
	id: "host-1",
	registrationGeneration: "generation-1",
	name: "My gate",
	host: "gate.example.test",
	port: 2202,
	user: "deploy",
	auth: "password",
	secretId: "legacy-password",
};

describe("SSH config route lifecycle", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		mocks.resolveSshConfigAlias.mockResolvedValue({ address, ownName: false });
	});

	it("preserves saved authentication while a Host starts to follow its alias", () => {
		expect(sshConfigRouteAdoptionUpdate(passwordHost, draft)).toEqual({
			expected: passwordHost,
			next: {
				name: passwordHost.name,
				sshConfigAlias: draft.sshConfigAlias,
				followsSshConfig: true,
				host: passwordHost.host,
				port: passwordHost.port,
				user: passwordHost.user,
				auth: "password",
				keyPath: undefined,
			},
		});
	});

	it("registers the address the alias leads to, not the one the scan read", async () => {
		// Dure's own scan skips the `Match` block that names it.
		const elsewhere = { ...address, host: "10.0.0.9" };
		mocks.resolveSshConfigAlias.mockResolvedValue({
			address: elsewhere,
			ownName: false,
		});
		const created = {
			host: { ...passwordHost, ...elsewhere },
			created: true,
		};
		mocks.createSshHostDurably.mockResolvedValue(created);
		await expect(registerSshConfigHostDurably(draft)).resolves.toEqual(created);
		expect(mocks.createSshHostDurably).toHaveBeenCalledWith(
			{ ...draft, ...elsewhere },
			undefined,
		);
	});

	it("updates only the Hosts that go where their alias leads without asking", async () => {
		const following = (id: string, over: Partial<SshHostConfig> = {}) => ({
			...passwordHost,
			auth: "auto" as const,
			secretId: undefined,
			sshConfigAlias: id,
			followsSshConfig: true as const,
			id,
			...over,
		});
		const now = { ...address, host: "10.0.8.21" };
		mocks.resolveSshConfigAlias.mockImplementation(async (alias: string) => {
			if (alias === "gone") throw new Error("gone");
			return { address: now, ownName: alias === "bare" };
		});
		await refreshFollowedSshHosts([
			following("moved"),
			following("there", now),
			following("bare"),
			following("gone"),
			following("with-password", { auth: "password" }),
			following("imported", { followsSshConfig: undefined }),
		]);
		expect(mocks.saveFollowedSshHostAddress.mock.calls).toEqual([
			["moved", "moved", now],
		]);
		// One that asks first is not even looked up.
		expect(mocks.resolveSshConfigAlias).not.toHaveBeenCalledWith(
			"with-password",
			expect.anything(),
		);
	});

	it("saves nothing for an alias that cannot be followed", async () => {
		mocks.resolveSshConfigAlias.mockRejectedValue(
			new Error("which Dure cannot follow"),
		);
		await expect(registerSshConfigHostDurably(draft)).rejects.toThrow(
			"cannot follow",
		);
		expect(mocks.createSshHostDurably).not.toHaveBeenCalled();
	});

	it("leaves a Host as it was saved on a backend that predates routes", async () => {
		mocks.resolveSshConfigAlias.mockResolvedValue(undefined);
		const imported = { ...passwordHost, sshConfigAlias: draft.sshConfigAlias };
		mocks.createSshHostDurably.mockResolvedValue({
			host: imported,
			created: false,
		});
		await expect(registerSshConfigHostDurably(draft)).resolves.toEqual({
			host: imported,
			created: false,
		});
		expect(mocks.updateSshHostCredentialsDurably).not.toHaveBeenCalled();
	});

	it("treats a Host that already follows the alias as a no-op", async () => {
		const established = {
			...passwordHost,
			sshConfigAlias: draft.sshConfigAlias,
			followsSshConfig: true as const,
		};
		mocks.createSshHostDurably.mockResolvedValue({
			host: established,
			created: false,
		});

		await expect(registerSshConfigHostDurably(draft)).resolves.toEqual({
			host: established,
			created: false,
		});
		expect(mocks.updateSshHostCredentialsDurably).not.toHaveBeenCalled();
	});

	it("routes only legacy provenance adoption through the durable lifecycle", async () => {
		const adopted = {
			...passwordHost,
			sshConfigAlias: draft.sshConfigAlias,
			registrationGeneration: "generation-2",
		};
		mocks.createSshHostDurably.mockResolvedValue({
			host: passwordHost,
			created: false,
		});
		mocks.updateSshHostCredentialsDurably.mockResolvedValue(adopted);

		await expect(registerSshConfigHostDurably(draft)).resolves.toEqual({
			host: adopted,
			created: false,
		});
		expect(mocks.updateSshHostCredentialsDurably).toHaveBeenCalledWith(
			sshConfigRouteAdoptionUpdate(passwordHost, draft),
		);
	});
});
