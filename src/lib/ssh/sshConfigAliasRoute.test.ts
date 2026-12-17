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
import type { SshAliasProxy } from "@/lib/ipc";
import {
	canFollowAlias,
	readSshConfigAliasRoute,
	resolveSshConfigAlias,
	type SshAliasRoute,
	type SshRouteChange,
	sshAliasChange,
	sshAliasProxyName,
	sshAliasRowNote,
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
	proxy: null,
	refusal: null,
};
const bastion: SshAliasProxy = { kind: "jump", hops: ["bastion", "ops@second:2200"] };

beforeEach(() => {
	mocks.backendSupports.mockReset().mockResolvedValue(true);
	mocks.sshConfigAliasRoute.mockReset();
});

describe("sshAliasChange", () => {
	const now = (over: object, routeChange?: SshRouteChange) => ({
		address: { ...address, ...over },
		...(routeChange ? { routeChange } : {}),
		accepted: false,
		proxy: null,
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

	it("returns the address a route the backend follows leads to, and the proxy on the way", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...report,
			proxy: bastion,
			routeDigest: "route.files",
			routeChange: "jump",
		});
		const saved = { ...address, auth: "auto" as const };
		await expect(resolveSshConfigAlias("db.corp", saved)).resolves.toEqual({
			address: { ...address, routeDigest: "route.files" },
			routeChange: "jump",
			accepted: true,
			proxy: bastion,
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
				proxy: bastion,
				refusal: "it connects through ProxyJump bastion,ops@second:2200",
			},
			message: () =>
				t("ssh.hostDialog.aliasUnsupported", {
					alias: "db.corp",
					route: "ProxyJump bastion → ops@second:2200",
				}),
			detail: "it connects through ProxyJump bastion,ops@second:2200",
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

describe("readSshConfigAliasRoute", () => {
	it("tells a route connections follow from one they can't, without throwing", async () => {
		mocks.sshConfigAliasRoute.mockResolvedValue({ ...report, proxy: bastion });
		await expect(readSshConfigAliasRoute("db.corp")).resolves.toEqual({
			kind: "follows",
			destination: { address, accepted: true, proxy: bastion },
		});
		mocks.sshConfigAliasRoute.mockResolvedValue({
			...report,
			proxy: { kind: "command" },
			refusal: "it connects through ProxyCommand",
		});
		await expect(readSshConfigAliasRoute("db.corp")).resolves.toEqual({
			kind: "refused",
			address: { host: "10.0.0.5", port: 2200, user: "ops" },
			proxy: { kind: "command" },
			detail: "it connects through ProxyCommand",
		});
		mocks.sshConfigAliasRoute.mockRejectedValue("`ssh -G db.corp` failed");
		await expect(readSshConfigAliasRoute("db.corp")).resolves.toEqual({
			kind: "unresolved",
			detail: "`ssh -G db.corp` failed",
		});
	});
});

describe("the route an alias names", () => {
	it("uses OpenSSH's own words, with the jump hosts in the order they are taken", () => {
		expect(sshAliasProxyName(bastion)).toBe("ProxyJump bastion → ops@second:2200");
		expect(sshAliasProxyName({ kind: "command" })).toBe("ProxyCommand");
	});
});

describe("what an SSH config row says beside its alias", () => {
	const listed = { host: "10.0.0.5", port: 2200, user: "ops" };
	const follows = (
		over: Partial<typeof address> = {},
		proxy: SshAliasProxy | null = null,
	): SshAliasRoute => ({
		kind: "follows",
		destination: { address: { ...address, ...over }, accepted: true, proxy },
	});
	const via = (route: string) => t("ssh.aliasRoute.via", { route });
	/** The row's line as it reads, its words joined. */
	const line = (route: SshAliasRoute | undefined, at = listed) =>
		sshAliasRowNote("db.corp", route, at).detail?.join(" ");

	it("says nothing of a direct route to the address the row stands for", () => {
		expect(sshAliasRowNote("db.corp", follows(), listed)).toEqual({});
		// Nor before the route is read, or of one OpenSSH could not resolve.
		expect(sshAliasRowNote("db.corp", undefined, listed)).toEqual({});
		expect(
			sshAliasRowNote("db.corp", { kind: "unresolved", detail: "no ssh" }, listed),
		).toEqual({});
	});

	it("names the proxy on the way", () => {
		expect(line(follows({}, bastion))).toBe(via("ProxyJump bastion → ops@second:2200"));
		expect(line(follows({}, { kind: "command" }))).toBe(via("ProxyCommand"));
	});

	it("keeps each host whole where the line wraps, and each arrow with the hop it leads to", () => {
		const chain = { kind: "jump" as const, hops: ["jump-1.corp", "ssh://eu-gate", "db"] };
		const words = sshAliasRowNote("db.corp", follows({ host: "db-2.corp" }, chain), listed).detail;
		expect(words).toEqual(
			expect.arrayContaining([
				"ops@db-2.corp:2200",
				"ProxyJump",
				"jump-1.corp",
				"→ ssh://eu-gate",
				"→ db",
			]),
		);
		// The message's own words stand around them, in this window's language.
		expect(words?.join(" ")).toBe(
			`ops@db-2.corp:2200 ${via("ProxyJump jump-1.corp → ssh://eu-gate → db")}`,
		);
	});

	it("names the address, port or account OpenSSH resolves where it is another", () => {
		for (const over of [{ host: "10.0.0.9" }, { port: 22 }, { user: "root" }]) {
			const reached = { ...listed, ...over };
			expect(line(follows(over))).toBe(`${reached.user}@${reached.host}:${reached.port}`);
		}
		expect(line(follows({ host: "10.0.0.9" }, bastion))).toBe(
			`ops@10.0.0.9:2200 ${via("ProxyJump bastion → ops@second:2200")}`,
		);
		// The same address, written another way, is not another one.
		expect(line(follows({ host: "DB.Example" }), { ...listed, host: "db.example" })).toBeUndefined();
	});

	it("says why this computer cannot follow a route it refuses", () => {
		const refused: SshAliasRoute = {
			kind: "refused",
			address: listed,
			proxy: bastion,
			detail: "it connects through ProxyJump bastion,ops@second:2200",
		};
		expect(line(refused)).toBe(via("ProxyJump bastion → ops@second:2200"));
		expect(sshAliasRowNote("db.corp", refused, listed).refusal).toBe(
			t("ssh.hostDialog.aliasUnsupported", {
				alias: "db.corp",
				route: "ProxyJump bastion → ops@second:2200",
			}),
		);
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
