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
	resolveSshConfigAlias,
	type SshRouteChange,
	sshAliasChange,
} from "./sshConfigAliasRoute";

const address = {
	host: "10.0.0.5",
	port: 2200,
	user: "ops",
	knownHostsName: "db-trust",
};
const report = {
	...address,
	accepted: true,
	lost: null,
	route: null,
	refusal: null,
};

beforeEach(() => {
	mocks.backendSupports.mockReset().mockResolvedValue(true);
	mocks.sshConfigAliasRoute.mockReset();
});

describe("sshAliasChange", () => {
	const now = (over: object, routeChange?: SshRouteChange) => ({
		address: { ...address, ...over },
		...(routeChange ? { routeChange } : {}),
		accepted: false,
	});

	it("names what differs, the address first", () => {
		expect(sshAliasChange(address, now({ host: "10.0.0.9" }, "jump"))).toBe("address");
		expect(sshAliasChange(address, now({ knownHostsName: "db-b" }))).toBe("name");
		// Only the way there, as the backend tells it.
		for (const change of ["jump", "command", "direct", "knownHostsFiles"] as const) {
			expect(sshAliasChange(address, now({}, change))).toBe(change);
		}
	});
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
			routeDigest: "route.files",
			routeChange: "jump",
		});
		const saved = { ...address, auth: "auto" as const };
		await expect(resolveSshConfigAlias("db.corp", saved)).resolves.toEqual({
			address: { ...address, routeDigest: "route.files" },
			routeChange: "jump",
			accepted: true,
		});
		expect(mocks.sshConfigAliasRoute).toHaveBeenCalledWith("db.corp", saved);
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

describe("a command for a Host that follows an alias", () => {
	const host = {
		...address,
		id: "host-1",
		name: "db",
		auth: "auto" as const,
		sshConfigAlias: "db.corp",
		followsSshConfig: true as const,
	};

	it("is taken where the backend would connect", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...report,
			host: "10.0.0.9",
		});
		await expect(canFollowAlias(host)).resolves.toBe(true);
		expect(mocks.sshConfigAliasRoute).toHaveBeenCalledWith("db.corp", host);
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...report,
			accepted: false,
		});
		await expect(canFollowAlias(host)).resolves.toBe(false);
	});

	it("is left to ssh when the typed port is not the one the alias leads to", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({ ...report, port: 22 });
		await expect(canFollowAlias(host, 2200)).resolves.toBe(false);
		await expect(canFollowAlias(host, 22)).resolves.toBe(true);
	});

	it("is left to ssh once the alias is gone", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		mocks.sshConfigAliasRoute.mockResolvedValue({ ...report, lost: "gone" });
		await expect(canFollowAlias(host)).resolves.toBe(false);
		warn.mockRestore();
	});

	it("needs no answer when the Host is dialled at its address", async () => {
		await expect(
			canFollowAlias({ ...host, followsSshConfig: undefined }),
		).resolves.toBe(true);
		expect(mocks.sshConfigAliasRoute).not.toHaveBeenCalled();
	});
});
