import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	backendSupports: vi.fn(),
	sshConfigAliasRoute: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
	BACKEND_FEATURES: { sshConfigAliasRoute: "ssh.config-alias-route-v1" },
	backendSupports: mocks.backendSupports,
	sshConfigAliasRoute: mocks.sshConfigAliasRoute,
}));

import { leadsWhereSaved, resolveSshConfigAlias } from "./sshConfigAliasRoute";

const address = { host: "10.0.0.5", port: 2200, user: "ops" };

describe("resolveSshConfigAlias", () => {
	beforeEach(() => {
		mocks.backendSupports.mockReset().mockResolvedValue(true);
		mocks.sshConfigAliasRoute.mockReset();
	});

	it("returns the address a route the backend follows leads to", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...address,
			route: "ProxyJump bastion",
			refusal: null,
		});
		await expect(resolveSshConfigAlias("db.corp", "10.0.0.5")).resolves.toEqual(
			address,
		);
		expect(mocks.sshConfigAliasRoute).toHaveBeenCalledWith(
			"db.corp",
			"10.0.0.5",
		);
	});

	it("refuses a route this platform cannot follow", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...address,
			route: "ProxyJump bastion",
			refusal:
				"it connects through ProxyJump bastion, which Dure cannot follow",
		});
		await expect(resolveSshConfigAlias("db.corp")).rejects.toMatchObject({
			code: "ssh_config_route_unsupported",
			message: expect.stringContaining("ProxyJump bastion"),
		});
	});

	it("refuses an alias OpenSSH cannot resolve instead of guessing its route", async () => {
		mocks.sshConfigAliasRoute.mockRejectedValue(
			"could not follow the route of SSH config alias db.corp: `ssh -G db.corp` failed: program not found",
		);
		await expect(resolveSshConfigAlias("db.corp")).rejects.toMatchObject({
			code: "ssh_config_route_unavailable",
			message: expect.stringContaining("ssh -G db.corp"),
		});
	});

	it("leaves a backend that predates routes to dial as it did", async () => {
		mocks.backendSupports.mockResolvedValue(false);
		await expect(resolveSshConfigAlias("db.corp")).resolves.toBeUndefined();
		expect(mocks.sshConfigAliasRoute).not.toHaveBeenCalled();
	});
});

describe("leadsWhereSaved", () => {
	const host = {
		...address,
		id: "host-1",
		name: "db",
		auth: "auto" as const,
		sshConfigAlias: "db.corp",
		followsSshConfig: true as const,
	};
	const answer = (route: typeof address) =>
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...route,
			route: null,
			refusal: null,
		});

	beforeEach(() => {
		mocks.backendSupports.mockReset().mockResolvedValue(true);
		mocks.sshConfigAliasRoute.mockReset();
	});

	it("compares a Host that follows an alias with where the alias leads", async () => {
		answer(address);
		await expect(leadsWhereSaved(host)).resolves.toBe(true);
		answer({ ...address, host: "10.0.0.9" });
		await expect(leadsWhereSaved(host)).resolves.toBe(false);
		mocks.sshConfigAliasRoute.mockRejectedValue("no address any more");
		await expect(leadsWhereSaved(host)).resolves.toBe(false);
	});

	it("asks nothing about a Host that is dialled at its address", async () => {
		await expect(
			leadsWhereSaved({ ...host, followsSshConfig: undefined }),
		).resolves.toBe(true);
		expect(mocks.sshConfigAliasRoute).not.toHaveBeenCalled();
	});
});
