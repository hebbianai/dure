import { beforeEach, describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { AccountProfile, Project, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	hostRoute: vi.fn(),
	run: vi.fn(),
	gitExec: vi.fn(),
	registry: vi.fn(),
	register: vi.fn(),
	ensureDefaults: vi.fn(),
	presentManaged: vi.fn(),
	presentManagedBackground: vi.fn(),
	presentStructured: vi.fn(),
	presentStructuredBackground: vi.fn(),
	recheckBackends: vi.fn(),
}));
/** The Backends page's statuses. */
const page = vi.hoisted(() => ({
	backends: [] as { profileId: string; kind: string }[],
}));

vi.mock("@/lib/platform/backendCompatibilityStore", () => ({
	recheckBackends: mocks.recheckBackends,
	useBackendCompatibilityStore: {
		getState: () => page,
	},
}));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	resolveSshHostDureBackendRouteAuthority: mocks.hostRoute,
}));
vi.mock("@/lib/ipc/dureBackend", async (importOriginal) => ({
	...(await importOriginal<object>()),
	assertDureBackendRouteAuthority: async (authority: unknown) => authority,
}));
vi.mock("@/lib/ipc/dureAgentRun", async (importOriginal) => ({
	...(await importOriginal<object>()),
	createDureAgentRunTransport: () => ({ run: mocks.run }),
}));
vi.mock("@/lib/scm/history/git", async (importOriginal) => ({
	...(await importOriginal<object>()),
	gitExec: mocks.gitExec,
}));
vi.mock("@/lib/ipc/dureAccountRecovery", async (importOriginal) => ({
	...(await importOriginal<object>()),
	createAccountRecoveryClient: () => ({ get: mocks.registry }),
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (importOriginal) => ({
	...(await importOriginal<object>()),
	registerDureProviderCredentialProfile: mocks.register,
}));
vi.mock("@/lib/settings/providerLaunchDefaults", async (importOriginal) => ({
	...(await importOriginal<object>()),
	ensureProviderLaunchDefaultsProjection: mocks.ensureDefaults,
}));
vi.mock("@/lib/cli/cliManagedRunPresentation", async (importOriginal) => ({
	...(await importOriginal<object>()),
	presentManagedRun: mocks.presentManaged,
}));
vi.mock(
	"@/lib/cli/managedRunBackgroundPresentation",
	async (importOriginal) => ({
		...(await importOriginal<object>()),
		presentManagedRunInBackground: mocks.presentManagedBackground,
	}),
);
vi.mock("@/lib/agents/structuredRunPresentation", async (importOriginal) => ({
	...(await importOriginal<object>()),
	presentStructuredRun: mocks.presentStructured,
	presentStructuredRunInBackground: mocks.presentStructuredBackground,
}));

import {
	type CanonicalAddAgentRunPolicy,
	prepareCanonicalAddAgentRun,
	supportsCanonicalAddAgentRun,
	runCanonicalAddAgentPresenting,
} from "@/lib/agents/addAgentCanonicalRun";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

const host: SshHostConfig = {
	id: "host-build",
	name: "Build box",
	host: "backend.example.test",
	port: 22,
	user: "dure",
	auth: "auto",
};
const project: Project = {
	id: "ssh-project",
	name: "app",
	path: "/srv/app",
	kind: "ssh",
	sshHostId: host.id,
	isRepo: true,
};
const authority = testDureBackendRouteAuthority(
	"dure-local",
	"generation-1",
	"build",
);
const policy: CanonicalAddAgentRunPolicy = {
	project,
	agentName: "fix-x",
	provider: "claude",
	accountId: null,
	useWorktree: true,
	worktreePlan: {
		branch: "agent/fix-x",
		action: "create-new-branch",
		mode: "new-branch",
		branchExists: false,
		baseRef: "main",
		worktreePath: "/srv/app/.worktrees/fix-x",
	},
	setupCommand: null,
	actionId: "action-1",
};
const nativeRun = {
	schemaVersion: 1,
	backend: authority.backend,
	operationId: "op-1",
	agentId: "agent-1",
	agentName: "fix-x",
	projectId: "backend-project",
	providerId: "claude",
	executionProfile: { kind: "provider_default" },
	interactionProfile: "native_cli",
	preparedSessionId: "session-1",
	sessionId: "session-1",
	launchIdempotencyKey: "spawn-runtime:op-1",
	workspaceId: "workspace-1",
	providerConversationRef: null,
	worktree: {
		kind: "dedicated",
		branch: "agent/fix-x",
		directoryName: "fix-x",
	},
	generation: {},
	permissionMode: "default",
};
const chatRun = {
	...nativeRun,
	interactionProfile: "structured_protocol",
	backendProfileId: "build",
	interactionSessionId: "interaction-1",
};
const pane = { spaceId: "space-1", windowLabel: "main" };

beforeEach(() => {
	for (const mock of Object.values(mocks)) mock.mockReset();
	mocks.hostRoute.mockResolvedValue(authority);
	mocks.run.mockResolvedValue(nativeRun);
	mocks.gitExec.mockResolvedValue({
		stdout: "c".repeat(40),
		stderr: "",
		code: 0,
	});
	useStore.setState({ sshHosts: [host], skipPermissions: {} });
});

describe("a new agent in an SSH project", () => {
	it("is the app's own launch when the Host has no backend", async () => {
		mocks.hostRoute.mockResolvedValue(undefined);

		await expect(prepareCanonicalAddAgentRun(policy)).resolves.toBeNull();
		await expect(
			runCanonicalAddAgentPresenting(policy, pane),
		).resolves.toBeNull();
		expect(mocks.run).not.toHaveBeenCalled();
	});

	it("starts through the Host's backend, from the Host's own commit", async () => {
		const prepared = await prepareCanonicalAddAgentRun(policy);

		expect(mocks.hostRoute).toHaveBeenCalledWith(host.id, [host]);
		expect(prepared?.routeAuthority).toEqual(authority);
		expect(mocks.gitExec).toHaveBeenCalledWith(project, [
			"rev-parse",
			"--verify",
			"main^{commit}",
		]);
		expect(prepared?.request).toMatchObject({
			projectPath: "/srv/app",
			worktree: { kind: "dedicated", baseCommitSha: "c".repeat(40) },
		});
	});

	it("shows a terminal and a chat on that Host", async () => {
		const target = { executionTarget: authority.target };

		await runCanonicalAddAgentPresenting(policy, pane);
		expect(mocks.presentManaged).toHaveBeenCalledWith(
			expect.objectContaining({
				...authority.target,
				backendProfileId: "build",
				agentId: "agent-1",
				projectPath: "/srv/app",
				spaceId: "space-1",
			}),
		);

		mocks.run.mockResolvedValue(chatRun);
		await runCanonicalAddAgentPresenting(policy, pane);
		expect(mocks.presentStructured).toHaveBeenCalledWith(
			chatRun,
			expect.objectContaining({ ...target, projectPath: "/srv/app" }),
		);

		await runCanonicalAddAgentPresenting(policy, null);
		expect(mocks.presentStructuredBackground).toHaveBeenCalledWith(
			chatRun,
			expect.objectContaining(target),
		);

		mocks.run.mockResolvedValue(nativeRun);
		await runCanonicalAddAgentPresenting(policy, null);
		expect(mocks.presentManagedBackground).toHaveBeenCalledWith(
			nativeRun,
			expect.objectContaining({ route: authority }),
		);
	});

	it("keeps this app's permission setting, not the Host backend's", async () => {
		const permission = async (
			override?: CanonicalAddAgentRunPolicy["permissionOverride"],
		) =>
			(
				await prepareCanonicalAddAgentRun({
					...policy,
					...(override ? { permissionOverride: override } : {}),
				})
			)?.request.permissionOverride;

		expect(await permission()).toBe("require_approvals");
		// The setting is read once this computer's backend has published it.
		mocks.ensureDefaults.mockImplementation(async () => {
			useStore.setState({ skipPermissions: { claude: true } });
		});
		expect(await permission()).toBe("bypass_approvals");
		expect(await permission("auto_edit")).toBe("auto_edit");
	});

	it("starts on a login the Host's backend registered, copying nothing to it (#1432)", async () => {
		mocks.registry.mockResolvedValue({
			profiles: [
				{
					schemaVersion: 1,
					providerId: "claude",
					referenceId: "claude-work",
					credentialGeneration: "generation-3",
				},
			],
		});

		const prepared = await prepareCanonicalAddAgentRun({
			...policy,
			accountId: "claude-work",
		});

		expect(mocks.registry).toHaveBeenCalledExactlyOnceWith("claude", authority);
		expect(mocks.register).not.toHaveBeenCalled();
		expect(prepared?.request.executionProfile).toEqual({
			kind: "credential_reference",
			reference_id: "claude-work",
			credential_generation: "generation-3",
		});
	});

	it("takes a launch that carries this computer's account through the Host's backend, on its login of that ID or its default", async () => {
		// Quick add and quick dispatch attach the active account before the route is known.
		const account: AccountProfile = {
			id: "claude-work",
			name: "work",
			provider: "claude",
			dir: "/home/me/.dure/accounts/claude-work",
		};
		const launch = { ...policy, accountId: account.id, account };
		expect(supportsCanonicalAddAgentRun(launch)).toBe(true);

		mocks.registry.mockResolvedValueOnce({
			profiles: [
				{ schemaVersion: 1, providerId: "claude", referenceId: "claude-work", credentialGeneration: "generation-9" },
			],
		});
		expect((await prepareCanonicalAddAgentRun(launch))?.request.executionProfile).toEqual({
			kind: "credential_reference",
			reference_id: "claude-work",
			credential_generation: "generation-9",
		});
		mocks.registry.mockResolvedValueOnce({ profiles: [] });
		expect((await prepareCanonicalAddAgentRun({ ...launch, actionId: "quick-2" }))?.request.executionProfile).toEqual({
			kind: "provider_default",
		});
		expect(mocks.register).not.toHaveBeenCalled();
	});

	it("does not start on a login the Host's backend did not register", async () => {
		mocks.registry.mockResolvedValue({ profiles: [] });
		await expect(
			prepareCanonicalAddAgentRun({ ...policy, accountId: "account-work" }),
		).rejects.toThrow("credential_reference_unavailable");
		expect(mocks.register).not.toHaveBeenCalled();
	});

	it.each([
		["backend_transport_ssh_failed", "agents.hostBackend.unreachable"],
		["backend_transport_timeout", "agents.hostBackend.unreachable"],
		["backend_transport_generation_mismatch", "agents.hostBackend.replaced"],
		["backend_transport_capability_missing", "agents.hostBackend.outdated"],
	] as const)("names the Host when its backend refuses with %s", async (code, key) => {
		const failure = Object.assign(new Error("transport words"), {
			code,
			details: { retry: "same_intent" },
		});
		const named = {
			code,
			message: t(key, { host: host.name, page: t("settings.nav.servers") }),
			details: failure.details,
			cause: failure,
		};

		mocks.run.mockRejectedValue(failure);
		await expect(
			runCanonicalAddAgentPresenting(policy, pane),
		).rejects.toMatchObject(named);

		// Settings → Servers, which the sentence names, shows it at once.
		expect(mocks.recheckBackends).toHaveBeenCalledTimes(1);

		mocks.hostRoute.mockRejectedValue(failure);
		await expect(prepareCanonicalAddAgentRun(policy)).rejects.toMatchObject(
			named,
		);
	});

	it("says the Host has no backend any more only as its row does, and only for a backend that gave no answer", async () => {
		const failWith = (code: string, details?: Record<string, unknown>) =>
			mocks.run.mockRejectedValue(
				Object.assign(new Error("words"), { code, details }),
			);
		const said = () =>
			runCanonicalAddAgentPresenting(policy, pane).then(
				() => "",
				(error: Error) => error.message,
			);
		const { profileId } = await mocks.hostRoute();
		const gone = t("agents.hostBackend.gone", { host: host.name, page: t("settings.nav.servers") });
		const unreachable = t("agents.hostBackend.unreachable", {
			host: host.name,
			page: t("settings.nav.servers"),
		});

		failWith("backend_transport_ssh_failed", { gateway: "notFound" });
		page.backends = [{ profileId, kind: "gone" }];
		expect(await said()).toBe(gone);
		// The server is off now, whatever the row still says.
		failWith("backend_transport_ssh_failed");
		expect(await said()).toBe(unreachable);
		failWith("backend_transport_ssh_failed", { gateway: "notFound" });
		page.backends = [
			{ profileId, kind: "unreachable" },
			{ profileId: "another", kind: "gone" },
		];
		expect(await said()).toBe(unreachable);
		page.backends = [{ profileId, kind: "gone" }];
		failWith("backend_transport_generation_mismatch");
		expect(await said()).toBe(
			t("agents.hostBackend.replaced", { host: host.name, page: t("settings.nav.servers") }),
		);
		page.backends = [];
	});

	it("doesn't blame the Host when this computer's own backend is down", async () => {
		const failure = Object.assign(new Error("local backend is not running"), {
			code: "backend_transport_unavailable",
		});
		mocks.ensureDefaults.mockRejectedValue(failure);

		await expect(prepareCanonicalAddAgentRun(policy)).rejects.toBe(failure);
		expect(mocks.recheckBackends).not.toHaveBeenCalled();
	});

	it("leaves a launch no backend takes to the app, unless the Host's backend can't be used", async () => {
		const account: AccountProfile = {
			id: "account-kimi",
			name: "kimi",
			provider: "kimi",
			dir: "/home/me/.dure/accounts/kimi",
		};
		const unsupported = {
			...policy,
			provider: "kimi" as const,
			accountId: account.id,
			account,
		};
		await expect(prepareCanonicalAddAgentRun(unsupported)).resolves.toBeNull();

		mocks.hostRoute.mockRejectedValue(
			Object.assign(new Error("exit 255"), {
				code: "backend_transport_ssh_failed",
			}),
		);
		await expect(prepareCanonicalAddAgentRun(unsupported)).rejects.toThrow(
			t("agents.hostBackend.unreachable", { host: host.name, page: t("settings.nav.servers") }),
		);
	});

	it("passes on a failure that isn't about reaching the backend", async () => {
		const failure = Object.assign(new Error("no claude there"), {
			code: "agent_spawn_provider_unavailable",
		});
		mocks.run.mockRejectedValue(failure);
		await expect(runCanonicalAddAgentPresenting(policy, pane)).rejects.toBe(
			failure,
		);
		expect(mocks.recheckBackends).not.toHaveBeenCalled();
	});
});
