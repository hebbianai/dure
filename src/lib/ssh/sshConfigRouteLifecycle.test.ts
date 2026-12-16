import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	createSshHostDurably: vi.fn(),
	updateSshHostCredentialsDurably: vi.fn(),
	recordLearnedSshRoute: vi.fn(async () => 1),
	resolveSshConfigAlias: vi.fn(),
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	unlisten: vi.fn(),
}));

vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: vi.fn(
		async (event: string, handler: (event: { payload: unknown }) => void) => {
			mocks.listeners.set(event, handler);
			return mocks.unlisten;
		},
	),
}));

vi.mock("@/lib/ssh/sshConfigAliasRoute", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshConfigAliasRoute")>()),
	resolveSshConfigAlias: mocks.resolveSshConfigAlias,
}));

vi.mock("@/lib/ssh/sshCredentialLifecycle", () => ({
	createSshHostDurably: mocks.createSshHostDurably,
	recordLearnedSshRoute: mocks.recordLearnedSshRoute,
	updateSshHostCredentialsDurably: mocks.updateSshHostCredentialsDurably,
}));

import {
	registerSshConfigHostDurably,
	sshConfigRouteAdoptionUpdate,
	startLearnedSshRouteRecording,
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
const address = {
	host: "gate.example.test",
	port: 2202,
	user: "deploy",
	knownHostsName: "gate-trust",
};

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
		mocks.resolveSshConfigAlias.mockResolvedValue({ address, accepted: true });
	});

	it("preserves saved authentication while a Host starts to follow its alias", () => {
		const resolved = { ...draft, ...address };
		expect(sshConfigRouteAdoptionUpdate(passwordHost, resolved)).toEqual({
			expected: passwordHost,
			next: {
				name: passwordHost.name,
				sshConfigAlias: draft.sshConfigAlias,
				followsSshConfig: true,
				host: passwordHost.host,
				port: passwordHost.port,
				user: passwordHost.user,
				knownHostsName: "gate-trust",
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
			accepted: true,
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
			sshConfigRouteAdoptionUpdate(passwordHost, { ...draft, ...address }),
		);
	});
});

describe("routes learned for Hosts saved before Dure kept one", () => {
	const learned = {
		sshConfigAlias: "gate",
		host: "gate.example.test",
		port: 2202,
		user: "deploy",
		knownHostsName: "gate-trust",
		routeDigest: "route.files",
	};

	it("saves each one the backend tells, and nothing else", async () => {
		const stop = startLearnedSshRouteRecording();
		await vi.waitFor(() =>
			expect(mocks.listeners.has("dure://ssh/route-learned")).toBe(true),
		);
		const tell = mocks.listeners.get("dure://ssh/route-learned");
		tell?.({ payload: learned });
		tell?.({ payload: { ...learned, routeDigest: 7 } });
		tell?.({ payload: "route.files" });
		expect(mocks.recordLearnedSshRoute.mock.calls).toEqual([[learned]]);
		stop();
		expect(mocks.unlisten).toHaveBeenCalledOnce();
	});

	it("listens in the main window, which alone writes Hosts, for its whole life", () => {
		const app = readFileSync(
			fileURLToPath(new URL("../../App.tsx", import.meta.url)),
			"utf8",
		);
		expect(app).toMatch(
			/\n\s+useEffect\(\(\) => \(isMainWindow\(\) \? startLearnedSshRouteRecording\(\) : undefined\), \[\]\);\n/,
		);
		expect(app.match(/startLearnedSshRouteRecording\b/g)).toHaveLength(2);
	});
});
