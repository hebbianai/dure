import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	backendSupports: vi.fn(),
	sshConfigAliasRoute: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
	BACKEND_FEATURES: { sshConfigAliasRoute: "ssh.config-alias-route-v1" },
	backendSupports: mocks.backendSupports,
	sshConfigAliasRoute: mocks.sshConfigAliasRoute,
}));

import { t } from "@/lib/i18n";
import {
	canFollowAlias,
	mustAcceptAddress,
	resolveSshConfigAlias,
} from "./sshConfigAliasRoute";

const address = { host: "10.0.0.5", port: 2200, user: "ops" };
const report = {
	...address,
	ownName: false,
	lost: null,
	route: null,
	refusal: null,
};

beforeEach(() => {
	mocks.backendSupports.mockReset().mockResolvedValue(true);
	mocks.sshConfigAliasRoute.mockReset();
});

describe("resolveSshConfigAlias", () => {
	let warn: ReturnType<typeof vi.spyOn>;
	beforeEach(() => {
		warn = vi.spyOn(console, "warn").mockImplementation(() => {});
	});
	afterEach(() => warn.mockRestore());

	it("returns the address a route the backend follows leads to", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...report,
			route: "ProxyJump bastion",
		});
		await expect(resolveSshConfigAlias("db.corp", "10.0.0.5")).resolves.toEqual(
			{ address, ownName: false },
		);
		expect(mocks.sshConfigAliasRoute).toHaveBeenCalledWith(
			"db.corp",
			"10.0.0.5",
		);
	});

	it.each([
		{
			code: "ssh_config_alias_lost",
			answer: { ...report, lost: "`ssh -G db.corp` names the host db.corp" },
			message: () => t("ssh.hostDialog.aliasLost", { alias: "db.corp" }),
			detail: "`ssh -G db.corp` names the host db.corp",
		},
		{
			code: "ssh_config_route_unsupported",
			answer: {
				...report,
				route: "ProxyJump bastion",
				refusal: "it connects through ProxyJump bastion",
			},
			message: () =>
				t("ssh.hostDialog.aliasUnsupported", {
					alias: "db.corp",
					route: "ProxyJump bastion",
				}),
			detail: "it connects through ProxyJump bastion",
		},
		{
			code: "ssh_config_route_unavailable",
			answer: "`ssh -G db.corp` failed: program not found",
			message: () => t("ssh.hostDialog.aliasUnresolved", { alias: "db.corp" }),
			detail: "`ssh -G db.corp` failed: program not found",
		},
	])(
		"says in plain words why an alias cannot be followed, and logs the rest: $code",
		async ({ code, answer, message, detail }) => {
			if (typeof answer === "string") {
				mocks.sshConfigAliasRoute.mockRejectedValue(answer);
			} else {
				mocks.sshConfigAliasRoute.mockResolvedValue(answer);
			}
			await expect(resolveSshConfigAlias("db.corp")).rejects.toMatchObject({
				code,
				message: message(),
			});
			expect(message()).toContain("db.corp");
			expect(message()).not.toContain("ssh -G");
			expect(warn).toHaveBeenCalledWith("[ssh config alias]", code, detail);
		},
	);

	it("leaves a backend that predates routes to dial as it did", async () => {
		mocks.backendSupports.mockResolvedValue(false);
		await expect(resolveSshConfigAlias("db.corp")).resolves.toBeUndefined();
		expect(mocks.sshConfigAliasRoute).not.toHaveBeenCalled();
	});
});

describe("a Host whose alias leads elsewhere", () => {
	const host = {
		...address,
		id: "host-1",
		name: "db",
		auth: "auto" as const,
		sshConfigAlias: "db.corp",
		followsSshConfig: true as const,
	};
	const moved = { ...address, host: "10.0.0.9" };

	it.each([
		{ auth: "auto" as const, ownName: false, asks: false },
		{ auth: "key" as const, ownName: false, asks: false },
		{ auth: "password" as const, ownName: false, asks: true },
		// It may have lost its port and user with its block.
		{ auth: "auto" as const, ownName: true, asks: true },
	])("waits for the person: %j", async ({ auth, ownName, asks }) => {
		const saved = { ...host, auth };
		expect(mustAcceptAddress(saved, { address: moved, ownName })).toBe(asks);
		expect(mustAcceptAddress(saved, { address, ownName })).toBe(false);
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...report,
			...moved,
			ownName,
		});
		await expect(canFollowAlias(saved)).resolves.toBe(!asks);
	});

	it("cannot be followed once the alias is gone, whatever the login", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		mocks.sshConfigAliasRoute.mockResolvedValue({ ...report, lost: "gone" });
		await expect(canFollowAlias(host)).resolves.toBe(false);
		warn.mockRestore();
	});

	it("is not asked about when it is dialled at its address", async () => {
		await expect(
			canFollowAlias({ ...host, followsSshConfig: undefined }),
		).resolves.toBe(true);
		expect(mocks.sshConfigAliasRoute).not.toHaveBeenCalled();
	});
});
