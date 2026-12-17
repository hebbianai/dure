// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SshAskedKeyCheck, SshKeyCheck } from "@/lib/ipc";
import type { SshConfigScan, SshHostConfig } from "@/types";
import type {
	CliHostKeyDependencies,
	CliHostLookupDependencies,
	CliHostPinDependencies,
	CliHostPortsDependencies,
} from "./cliHostRegistration";

const routeCheck = vi.hoisted(() =>
	vi.fn(
		async (
			_alias: string,
		): Promise<
			| {
					address: { host: string; port: number; user: string };
					accepted: boolean;
			  }
			| undefined
		> => undefined,
	),
);
vi.mock("@/lib/ssh/sshConfigAliasRoute", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshConfigAliasRoute")>()),
	resolveSshConfigAlias: routeCheck,
}));

const scan: SshConfigScan = {
	defaultUser: "local-user",
	files: [
		{
			path: "/home/local/.ssh/config",
			displayPath: "~/.ssh/config",
			hosts: [
				{
					alias: "ec2-106",
					hostName: "example.test",
					user: "ec2-user",
					identityFile: "~/.ssh/key.pem",
				},
				{
					alias: "behind-bastion",
					hostName: "10.0.0.5",
					user: "ec2-user",
				},
			],
		},
	],
};

async function boot() {
	vi.resetModules();
	const store = await import("@/store");
	await store.rehydrateAppStoreFromDurableStorage();
	const { handleCliHostRegistration } = await import("./cliHostRegistration");
	const lifecycle = await import("@/lib/ssh/sshCredentialLifecycle");
	const routes = await import("@/lib/ssh/sshConfigRouteLifecycle");
	const deps = {
		isMainWindow: () => true,
		claim: vi.fn(async () => true),
		scan: vi.fn(async () => scan),
		registerConfig: vi.fn(routes.registerSshConfigHostDurably),
		create: vi.fn(lifecycle.createSshHostDurably),
		checkKey: vi.fn(
			async (_host: SshHostConfig, _fingerprint?: string): Promise<SshKeyCheck | undefined> =>
				undefined,
		),
		noteAsker: vi.fn(),
	};
	return {
		store,
		deps,
		lifecycle,
		add: (params: Record<string, unknown>) =>
			handleCliHostRegistration(params, "registration", deps),
	};
}

describe("CLI SSH registration through the GUI durable owner", () => {
	let run: Awaited<ReturnType<typeof boot>>;
	beforeEach(async () => {
		localStorage.clear();
		routeCheck.mockClear();
		run = await boot();
	});
	afterEach(async () => {
		await run.store.durableAppStorage.flush();
		localStorage.clear();
		vi.resetModules();
	});

	it("persists config authentication and reuses the same Host after a fresh store boot", async () => {
		const first = await run.add({ sshConfigAlias: "EC2-106" });
		expect(first).toMatchObject({
			ok: true,
			registration: {
				created: true,
				persisted: true,
				host: {
					name: "ec2-106",
					host: "example.test",
					user: "ec2-user",
					port: 22,
					auth: "key",
					keyPath: "~/.ssh/key.pem",
					sshConfigAlias: "ec2-106",
				},
			},
		});
		await run.store.durableAppStorage.flush();
		run = await boot();
		const repeated = await run.add({ sshConfigAlias: "ec2-106" });
		expect(repeated).toMatchObject({
			ok: true,
			registration: { created: false, host: first?.registration?.host },
		});
		expect(run.store.useStore.getState().sshHosts).toHaveLength(1);
		expect(repeated?.registration?.host).not.toHaveProperty("secretId");
		expect(repeated?.registration?.host).not.toHaveProperty("password");
	});

	it("converges simultaneous CLI and GUI registration of an explicit key destination", async () => {
		const params = {
			host: "EXAMPLE.test",
			user: "ec2-user",
			keyPath: "~/.ssh/key.pem",
			name: "EC2",
		};
		const [cli, gui] = await Promise.all([
			run.add(params),
			run.lifecycle.createSshHostDurably({
				...params,
				host: "example.test",
				port: 22,
				auth: "key",
			}),
		]);
		expect(cli?.registration?.host.id).toBe(gui.host.id);
		expect(run.store.useStore.getState().sshHosts).toHaveLength(1);
		const saved = JSON.parse(
			localStorage.getItem(run.store.DURABLE_APP_STORE_NAME)!,
		);
		expect(saved.state.sshHosts).toHaveLength(1);
	});

	it("uses normal SSH authentication without a key and never scans config for direct fields", async () => {
		expect(
			await run.add({ host: "localhost", user: "user", port: 2200 }),
		).toMatchObject({
			ok: true,
			registration: {
				host: { host: "localhost", user: "user", port: 2200, auth: "auto" },
			},
		});
		expect(run.deps.scan).not.toHaveBeenCalled();
	});

	it.each([
		{},
		{ host: "example.test" },
		{ host: "example.test", user: "" },
		{ host: "example.test", user: "user", port: 0 },
		{ host: "example.test", user: "user", port: "22" },
		{ host: "ssh://example.test", user: "user" },
		{ host: "example.test", user: "user", password: "secret" },
		{ sshConfigAlias: "ec2-106", user: "override" },
	])("refuses invalid input before registration: %j", async (params) => {
		expect(await run.add(params)).toMatchObject({
			ok: false,
			error: { code: "invalid_request" },
		});
		expect(run.deps.create).not.toHaveBeenCalled();
		expect(run.deps.registerConfig).not.toHaveBeenCalled();
		expect(run.store.useStore.getState().sshHosts).toHaveLength(0);
	});

	it("reports absent aliases and registration failures without claiming persistence", async () => {
		expect(await run.add({ sshConfigAlias: "missing" })).toMatchObject({
			ok: false,
			error: { code: "ssh_config_host_not_found" },
		});
		run.deps.registerConfig.mockRejectedValueOnce(
			new Error("storage unavailable"),
		);
		expect(await run.add({ sshConfigAlias: "ec2-106" })).toEqual({
			ok: false,
			error: { code: "ssh_host_add_failed", message: "storage unavailable" },
		});
		expect(run.store.useStore.getState().sshHosts).toHaveLength(0);
	});

	it("registers an alias with the address its connections go to", async () => {
		// A `Match` block names another account and port than the scan read.
		const address = { host: "10.0.0.5", port: 2200, user: "ops" };
		routeCheck.mockResolvedValueOnce({ address, accepted: true });
		const result = await run.add({ sshConfigAlias: "behind-bastion" });
		expect(routeCheck).toHaveBeenCalledWith("behind-bastion");
		expect(result).toMatchObject({
			ok: true,
			registration: {
				created: true,
				host: { ...address, sshConfigAlias: "behind-bastion" },
			},
		});
		expect(run.store.useStore.getState().sshHosts).toEqual([
			expect.objectContaining(address),
		]);
	});

	it("refuses an alias whose route the app cannot follow before saving anything", async () => {
		routeCheck.mockRejectedValueOnce(
			Object.assign(
				new Error(
					"could not follow the route of SSH config alias behind-bastion: it connects through ProxyJump bastion, which Dure cannot follow on this platform yet",
				),
				{ code: "ssh_config_route_unsupported" },
			),
		);
		const result = await run.add({ sshConfigAlias: "behind-bastion" });
		expect(result).toMatchObject({
			ok: false,
			error: { code: "ssh_config_route_unsupported" },
		});
		expect(result?.error?.message).toContain("ProxyJump bastion");
		expect(run.store.useStore.getState().sshHosts).toHaveLength(0);
	});

	it("says what key the new Host's server shows, when the app can check it", async () => {
		const unknown: SshKeyCheck = {
			state: "unknown",
			fingerprint: "SHA256:shown",
			keyType: "ssh-ed25519",
			command: "ssh -o StrictHostKeyChecking=ask -- ec2-user@example.test",
			advice: "example.test has no enrolled known_hosts key. Connect once with `ssh …`.",
			refusal: { name: "example.test", jumpHost: false, reason: "unknown", connect: "ssh …" },
		};
		run.deps.checkKey.mockResolvedValueOnce(unknown);
		const checked = await run.add({ host: "example.test", user: "ec2-user" });
		expect(checked).toMatchObject({ ok: true, registration: { created: true, trust: unknown } });
		const saved = run.store.useStore.getState().sshHosts[0];
		expect(run.deps.checkKey).toHaveBeenCalledWith(saved, undefined);

		// An app backend that can't check says nothing about the key.
		const again = await run.add({ host: "example.test", user: "ec2-user" });
		expect(again).toMatchObject({ ok: true, registration: { created: false } });
		expect(again?.registration).not.toHaveProperty("trust");
	});

	it("passes a fingerprint given on the command line to the key check, and only one ssh-keygen prints", async () => {
		const fingerprint = `SHA256:${"k".repeat(43)}`;
		await run.add({ host: "example.test", user: "ec2-user", fingerprint });
		const saved = run.store.useStore.getState().sshHosts[0];
		expect(run.deps.checkKey).toHaveBeenCalledWith(saved, fingerprint);

		for (const wrong of ["MD5:12:34", `${fingerprint}=`, 42]) {
			expect(
				await run.add({ host: "other.example.test", user: "ec2-user", fingerprint: wrong }),
			).toMatchObject({ ok: false, error: { code: "invalid_request" } });
		}
		expect(run.store.useStore.getState().sshHosts).toHaveLength(1);
	});

	it("lets only the claiming main window register a Host", async () => {
		run.deps.isMainWindow = () => false;
		expect(await run.add({ sshConfigAlias: "ec2-106" })).toBeNull();
		expect(run.deps.claim).not.toHaveBeenCalled();
		run.deps.isMainWindow = () => true;
		run.deps.claim.mockResolvedValue(false);
		expect(await run.add({ sshConfigAlias: "ec2-106" })).toBeNull();
		expect(run.deps.scan).not.toHaveBeenCalled();
		expect(run.deps.registerConfig).not.toHaveBeenCalled();
	});
});

describe("CLI read of one registered SSH Host", () => {
	const host: SshHostConfig = {
		id: "host-vm1",
		name: "VM",
		host: "vm.example.test",
		port: 2222,
		user: "dure",
		auth: "key",
		keyPath: "~/.ssh/id_vm",
		secretId: "secret-not-for-the-cli",
		password: "legacy-password",
	};

	async function lookup(
		params: Record<string, unknown>,
		overrides: Partial<CliHostLookupDependencies> = {},
	) {
		const { handleCliHostLookup } = await import("./cliHostRegistration");
		return handleCliHostLookup(params, "lookup", {
			isMainWindow: () => true,
			claim: vi.fn(async () => true),
			hosts: () => [host],
			trustedKeys: vi.fn(async () => undefined),
			...overrides,
		});
	}

	it("returns that Host's connection fields and none of its secrets", async () => {
		const result = await lookup({ hostId: "host-vm1" });

		expect(result).toEqual({
			ok: true,
			host: {
				id: "host-vm1",
				name: "VM",
				host: "vm.example.test",
				port: 2222,
				user: "dure",
				auth: "key",
				followsSshConfig: false,
				keyPath: "~/.ssh/id_vm",
			},
		});
		expect(JSON.stringify(result)).not.toContain("secret-not-for-the-cli");
		expect(JSON.stringify(result)).not.toContain("legacy-password");
	});

	it("carries the keys trusted for that Host, or why there are none", async () => {
		const trusted = {
			state: "trusted" as const,
			keys: [{ keyType: "ssh-ed25519", blob: "AAAAkey", fingerprint: "SHA256:key" }],
		};
		const trustedKeys = vi.fn(async () => trusted);
		await expect(lookup({ hostId: "host-vm1" }, { trustedKeys })).resolves.toMatchObject({
			ok: true,
			host: { id: "host-vm1" },
			trust: trusted,
		});
		expect(trustedKeys).toHaveBeenCalledWith(host);

		const failed = vi.fn(async () => {
			throw new Error("ssh_host_trusted_keys_task_failed: gone");
		});
		await expect(lookup({ hostId: "host-vm1" }, { trustedKeys: failed })).resolves.toEqual({
			ok: false,
			error: { code: "ssh_host_lookup_failed", message: "ssh_host_trusted_keys_task_failed: gone" },
		});
	});

	it("says whether its connections follow its alias, and the known_hosts name they check the key under", async () => {
		const imported: SshHostConfig = {
			...host,
			sshConfigAlias: "vm",
			knownHostsName: "vm-trust",
		};
		const following: SshHostConfig = {
			...imported,
			id: "host-vm2",
			followsSshConfig: true,
		};
		const hosts = () => [imported, following];

		const result = await lookup({ hostId: "host-vm2" }, { hosts });
		expect(result).toMatchObject({
			ok: true,
			host: {
				sshConfigAlias: "vm",
				followsSshConfig: true,
				knownHostsName: "vm-trust",
			},
		});
		// Dialled as saved, so its key is checked under its address.
		const dialled = await lookup({ hostId: "host-vm1" }, { hosts });
		expect(dialled).toMatchObject({
			ok: true,
			host: { sshConfigAlias: "vm", followsSshConfig: false },
		});
		expect(JSON.stringify(dialled)).not.toContain("knownHostsName");
	});

	it("reports a Host that is not registered", async () => {
		await expect(lookup({ hostId: "host-missing" })).resolves.toEqual({
			ok: false,
			error: {
				code: "ssh_host_not_found",
				message: "SSH host host-missing is not registered in this app",
			},
		});
	});

	it("lets only the claiming main window answer", async () => {
		const claim = vi.fn(async () => true);
		await expect(
			lookup({ hostId: "host-vm1" }, { isMainWindow: () => false, claim }),
		).resolves.toBeNull();
		expect(claim).not.toHaveBeenCalled();
		await expect(
			lookup({ hostId: "host-vm1" }, { claim: vi.fn(async () => false) }),
		).resolves.toBeNull();
	});
});

describe("CLI pin of a backend profile's host keys", () => {
	const host: SshHostConfig = {
		id: "host-vm1",
		name: "VM",
		host: "vm.example.test",
		port: 2222,
		user: "dure",
		auth: "key",
		secretId: "secret-not-for-the-cli",
	};
	const fingerprint = `SHA256:${"k".repeat(43)}`;
	const asked = {
		hostId: "host-vm1",
		profileId: "vm-1",
		name: "[vm.example.test]:2222",
		fingerprints: [fingerprint],
	};

	async function pin(
		params: Record<string, unknown>,
		overrides: Partial<CliHostPinDependencies> = {},
	) {
		const { handleCliHostPin } = await import("./cliHostRegistration");
		return handleCliHostPin(params, "pin", {
			isMainWindow: () => true,
			claim: vi.fn(async () => true),
			hosts: () => [host],
			pin: vi.fn(async () => ({
				state: "pinned" as const,
				changed: true,
				keys: [{ keyType: "ssh-ed25519", fingerprint }],
			})),
			...overrides,
		});
	}

	it("asks the app to pin the keys the CLI verified, for that Host", async () => {
		const pinned = vi.fn(async () => ({
			state: "pinned" as const,
			changed: false,
			keys: [{ keyType: "ssh-ed25519", fingerprint }],
		}));
		await expect(pin(asked, { pin: pinned })).resolves.toEqual({
			ok: true,
			pin: { changed: false, keys: [{ keyType: "ssh-ed25519", fingerprint }] },
		});
		expect(pinned).toHaveBeenCalledWith(host, {
			profileId: "vm-1",
			name: "[vm.example.test]:2222",
			fingerprints: [fingerprint],
		});
	});

	it("passes on the app's refusal with its code", async () => {
		const refused = vi.fn(async () => ({
			state: "refused" as const,
			code: "ssh_host_keys_changed",
			message: "The keys Dure trusts for vm.example.test changed since they were read, so nothing was pinned.",
		}));
		await expect(pin(asked, { pin: refused })).resolves.toEqual({
			ok: false,
			error: {
				code: "ssh_host_keys_changed",
				message: "The keys Dure trusts for vm.example.test changed since they were read, so nothing was pinned.",
			},
		});
		const failed = vi.fn(async () => {
			throw new Error("ssh_profile_pin_task_failed: gone");
		});
		await expect(pin(asked, { pin: failed })).resolves.toEqual({
			ok: false,
			error: { code: "ssh_profile_pin_failed", message: "ssh_profile_pin_task_failed: gone" },
		});
	});

	it("refuses a malformed request before asking the app", async () => {
		const asks = vi.fn();
		for (const params of [
			{ ...asked, profileId: "../vm-1" },
			{ ...asked, fingerprints: [] },
			{ ...asked, fingerprints: ["SHA256:short"] },
			{ ...asked, fingerprints: [undefined] },
			{ ...asked, fingerprints: Array(65).fill(fingerprint) },
			{ ...asked, name: "" },
			{ ...asked, keys: ["db.example ssh-ed25519 AAAA"] },
		]) {
			await expect(pin(params, { pin: asks })).resolves.toMatchObject({
				ok: false,
				error: { code: "invalid_request" },
			});
		}
		await expect(pin({ ...asked, hostId: "host-missing" }, { pin: asks })).resolves.toMatchObject({
			ok: false,
			error: { code: "ssh_host_not_found" },
		});
		expect(asks).not.toHaveBeenCalled();
	});

	it("lets only the claiming main window answer", async () => {
		const asks = vi.fn();
		await expect(pin(asked, { isMainWindow: () => false, pin: asks })).resolves.toBeNull();
		await expect(pin(asked, { claim: vi.fn(async () => false), pin: asks })).resolves.toBeNull();
		expect(asks).not.toHaveBeenCalled();
	});
});

describe("CLI key check of one registered SSH Host", () => {
	const host: SshHostConfig = {
		id: "host-vm1",
		name: "VM",
		host: "vm.example.test",
		port: 2222,
		user: "dure",
		auth: "key",
		secretId: "secret-not-for-the-cli",
	};
	const known: SshKeyCheck = {
		state: "known",
		fingerprint: `SHA256:${"k".repeat(43)}`,
		keyType: "ssh-ed25519",
	};

	async function key(
		params: Record<string, unknown>,
		overrides: Partial<CliHostKeyDependencies> = {},
	) {
		const { handleCliHostKey } = await import("./cliHostRegistration");
		return handleCliHostKey(params, "key", {
			isMainWindow: () => true,
			claim: vi.fn(async () => true),
			hosts: () => [host],
			checkKey: vi.fn(async () => known),
			noteAsker: vi.fn(),
			...overrides,
		});
	}

	it("names the Agent in the CLI's Session as the one that asked about a key on the card", async () => {
		const { noteAsker } = await import("./cliHostRegistration");
		const { useStore } = await import("@/store");
		const { forgetSshKeyCardState } = await import("@/lib/ssh/sshKeyCardState");
		const waiting = {
			state: "unknown" as const,
			fingerprint: `SHA256:${"w".repeat(43)}`,
			keyType: "ssh-ed25519",
			command: "ssh -- vm.example.test",
			advice: "Accept it on the card.",
			refusal: { name: "[vm.example.test]:2222", jumpHost: false, reason: "unknown" as const, connect: "ssh -- vm.example.test" },
			ask: { state: "waiting" as const, since: "2026-12-15T04:00:00Z" },
		} satisfies SshAskedKeyCheck;
		const noted = vi.fn();
		await key({ hostId: "host-vm1", askerSessionId: "session-asker" }, {
			checkKey: vi.fn(async () => waiting),
			noteAsker: noted,
		});
		expect(noted).toHaveBeenCalledWith(host, waiting, "session-asker");
		const refused = await key({ hostId: "host-vm1", askerSessionId: "session\u0007" });
		expect(refused).toMatchObject({ ok: false, error: { code: "invalid_request" } });

		forgetSshKeyCardState();
		const { renderHook } = await import("@testing-library/react");
		const { useSshKeyAsker } = await import("@/lib/ssh/sshKeyCardState");
		const seen = renderHook(() =>
			useSshKeyAsker({ hostId: "host-vm1", fingerprint: waiting.fingerprint, since: waiting.ask.since }),
		);
		const agents = useStore.getState().agents;
		useStore.setState({
			agents: [
				...agents,
				{ ...(agents[0] ?? {}), id: "agent-asker", name: "asker", sessionId: "session-asker" } as (typeof agents)[number],
			],
		});
		// Only a waiting card for a key, and only an Agent the app lists.
		noteAsker(host, known, "session-asker");
		noteAsker(host, { ...waiting, ask: { state: "declined", since: waiting.ask.since } }, "session-asker");
		noteAsker(host, waiting, "session-nobody");
		noteAsker(host, waiting, undefined);
		seen.rerender();
		expect(seen.result.current).toBeUndefined();
		noteAsker(host, waiting, "session-asker");
		seen.rerender();
		expect(seen.result.current).toBe("agent-asker");
		useStore.setState({ agents });
		forgetSshKeyCardState();
	});

	it("checks the Host's key again, with a fingerprint where one was given", async () => {
		const checkKey = vi.fn(async () => known);
		const result = await key({ hostId: "host-vm1" }, { checkKey });
		expect(result).toEqual({
			ok: true,
			host: expect.objectContaining({ id: "host-vm1", host: "vm.example.test" }),
			trust: known,
		});
		expect(JSON.stringify(result)).not.toContain("secret-not-for-the-cli");
		expect(checkKey).toHaveBeenCalledWith(host, undefined);

		await key({ hostId: "host-vm1", fingerprint: known.fingerprint }, { checkKey });
		expect(checkKey).toHaveBeenLastCalledWith(host, known.fingerprint);
	});

	it("refuses another field, a fingerprint ssh-keygen would not print, or a Host it doesn't have", async () => {
		const checkKey = vi.fn(async () => known);
		await expect(key({ hostId: "host-vm1", accept: true }, { checkKey })).resolves.toMatchObject({
			ok: false,
			error: { code: "invalid_request" },
		});
		await expect(
			key({ hostId: "host-vm1", fingerprint: "SHA256:short" }, { checkKey }),
		).resolves.toMatchObject({ ok: false, error: { code: "invalid_request" } });
		await expect(key({ hostId: "host-missing" }, { checkKey })).resolves.toMatchObject({
			ok: false,
			error: { code: "ssh_host_not_found" },
		});
		expect(checkKey).not.toHaveBeenCalled();
	});

	it("lets only the claiming main window answer", async () => {
		await expect(key({ hostId: "host-vm1" }, { isMainWindow: () => false })).resolves.toBeNull();
		await expect(key({ hostId: "host-vm1" }, { claim: vi.fn(async () => false) })).resolves.toBeNull();
	});
});

describe("CLI ports of one registered SSH Host", () => {
	const host: SshHostConfig = {
		id: "host-vm1",
		name: "vm1",
		host: "vm.example.test",
		port: 22,
		user: "dure",
		auth: "key",
	};
	const python = {
		port: 8000,
		addresses: ["0.0.0.0"],
		forwardAddress: "127.0.0.1",
		process: { pid: 812, name: "python3" },
	};
	const vite = {
		port: 5173,
		addresses: ["::1"],
		forwardAddress: "::1",
		process: { pid: 900, name: "node" },
	};
	const open = (remotePort: number, localPort = remotePort, remoteAddress = "127.0.0.1") => ({
		hostId: "host-vm1",
		remotePort,
		remoteAddress,
		localPort,
	});

	function fakes(overrides: Partial<CliHostPortsDependencies> = {}) {
		let forwards = [open(3000, 3001)];
		const deps: CliHostPortsDependencies = {
			isMainWindow: () => true,
			claim: vi.fn(async () => true),
			hosts: () => [host],
			supported: async () => true,
			list: vi.fn(async () => [python, vite]),
			forwards: vi.fn(async () => forwards),
			kept: () => false,
			reopen: vi.fn(async () => {}),
			forward: vi.fn(async (_hostId, port) => {
				const opened = open(port.remotePort, port.remotePort, port.remoteAddress);
				forwards = [...forwards, opened];
				return opened;
			}),
			stop: vi.fn(async (_hostId, remotePort) => {
				forwards = forwards.filter((forward) => forward.remotePort !== remotePort);
			}),
			...overrides,
		};
		return deps;
	}

	async function ports(params: Record<string, unknown>, deps = fakes()) {
		const { handleCliHostPorts } = await import("./cliHostRegistration");
		return handleCliHostPorts(params, "ports", deps);
	}

	it("lists the Host's ports and this computer's forwards to them, by port", async () => {
		const deps = fakes();
		await expect(ports({ hostId: "host-vm1" }, deps)).resolves.toEqual({
			ok: true,
			host: { id: "host-vm1", name: "vm1" },
			ports: [
				{
					port: 3000,
					listening: false,
					forward: { remotePort: 3000, localPort: 3001, url: "http://localhost:3001/" },
				},
				{ port: 5173, listening: true, process: "node" },
				{ port: 8000, listening: true, process: "python3" },
			],
		});
		// Kept forwards a launch could not open open first, as in the Ports.
		expect(deps.reopen).toHaveBeenCalledWith("host-vm1");
	});

	it("forwards a port of the Host user's own to where the listing says", async () => {
		const deps = fakes();
		const result = await ports({ hostId: "host-vm1", forward: 5173 }, deps);
		expect(deps.forward).toHaveBeenCalledWith("host-vm1", {
			remotePort: 5173,
			remoteAddress: "::1",
		});
		expect(result).toMatchObject({
			ok: true,
			forwarded: { remotePort: 5173, localPort: 5173, url: "http://localhost:5173/" },
		});
		const rows = result && "ports" in result ? result.ports : [];
		expect(rows.find((row) => row.port === 5173)).toMatchObject({
			forward: { localPort: 5173 },
		});
		// One already forwarded is kept again, where it connects already.
		await ports({ hostId: "host-vm1", forward: 3000 }, deps);
		expect(deps.forward).toHaveBeenLastCalledWith("host-vm1", {
			remotePort: 3000,
			remoteAddress: "127.0.0.1",
		});
	});

	it("forwards no port the Host user's own processes don't listen on, nor any unread", async () => {
		const deps = fakes();
		await expect(ports({ hostId: "host-vm1", forward: 5432 }, deps)).resolves.toMatchObject({
			ok: false,
			error: { code: "ssh_host_port_not_listening" },
		});
		const unread = fakes({
			list: vi.fn(async () => {
				throw new Error("hmux_ssh_ports_unlisted: the Host has neither awk nor lsof");
			}),
		});
		await expect(ports({ hostId: "host-vm1", forward: 8000 }, unread)).resolves.toMatchObject({
			ok: false,
			error: { code: "ssh_host_ports_unlisted" },
		});
		expect(deps.forward).not.toHaveBeenCalled();
		expect(unread.forward).not.toHaveBeenCalled();
	});

	it("stops a forward, and says when there was none to stop", async () => {
		const deps = fakes();
		await expect(ports({ hostId: "host-vm1", stop: 3000 }, deps)).resolves.toMatchObject({
			ok: true,
			stopped: { remotePort: 3000, forwarded: true },
			ports: [{ port: 5173 }, { port: 8000 }],
		});
		await expect(ports({ hostId: "host-vm1", stop: 3000 }, deps)).resolves.toMatchObject({
			stopped: { remotePort: 3000, forwarded: false },
		});
		// A kept forward that is not open is stopped as well.
		await expect(
			ports({ hostId: "host-vm1", stop: 4000 }, { ...deps, kept: () => true }),
		).resolves.toMatchObject({ stopped: { remotePort: 4000, forwarded: true } });
		expect(deps.stop).toHaveBeenCalledTimes(3);
	});

	it("still answers with the forwards when the ports can't be read", async () => {
		const deps = fakes({
			list: vi.fn(async () => {
				throw new Error("hmux_ssh_ports_unlisted: the Host has neither awk nor lsof");
			}),
		});
		// A forward's server may still run: unread, nothing says it stopped.
		await expect(ports({ hostId: "host-vm1" }, deps)).resolves.toEqual({
			ok: true,
			host: { id: "host-vm1", name: "vm1" },
			listError: "the Host has neither awk nor lsof",
			ports: [
				{
					port: 3000,
					forward: { remotePort: 3000, localPort: 3001, url: "http://localhost:3001/" },
				},
			],
		});
	});

	it("refuses another field, a port out of range, both actions, or a Host it doesn't have", async () => {
		const deps = fakes();
		for (const params of [
			{ hostId: "host-vm1", local: 3000 },
			{ hostId: "host-vm1", forward: 8000, remoteAddress: "10.0.0.5" },
			{ hostId: "host-vm1", fingerprint: `SHA256:${"k".repeat(43)}` },
			{ hostId: "host-vm1", forward: 0 },
			{ hostId: "host-vm1", stop: "3000" },
			{ hostId: "host-vm1", forward: 3000, stop: 3000 },
		]) {
			await expect(ports(params, deps)).resolves.toMatchObject({
				ok: false,
				error: { code: "invalid_request" },
			});
		}
		await expect(ports({ hostId: "host-missing" }, deps)).resolves.toMatchObject({
			ok: false,
			error: { code: "ssh_host_not_found" },
		});
		await expect(
			ports({ hostId: "host-vm1" }, { ...deps, supported: async () => false }),
		).resolves.toMatchObject({ ok: false, error: { code: "ssh_host_ports_unsupported" } });
		expect(deps.list).not.toHaveBeenCalled();
		expect(deps.forward).not.toHaveBeenCalled();
	});

	it("says why a forward could not open", async () => {
		const deps = fakes({
			forward: vi.fn(async () => {
				throw new Error("remote_port_forward_unavailable: no loopback port is free");
			}),
		});
		await expect(ports({ hostId: "host-vm1", forward: 8000 }, deps)).resolves.toMatchObject({
			ok: false,
			error: { message: "remote_port_forward_unavailable: no loopback port is free" },
		});
	});

	it("lets only the claiming main window answer", async () => {
		await expect(
			ports({ hostId: "host-vm1" }, fakes({ isMainWindow: () => false })),
		).resolves.toBeNull();
		await expect(
			ports({ hostId: "host-vm1" }, fakes({ claim: vi.fn(async () => false) })),
		).resolves.toBeNull();
	});
});
