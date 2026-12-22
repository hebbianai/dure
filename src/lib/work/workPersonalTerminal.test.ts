// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { agentKey } from "@/lib/work/conversationList";
import {
	parseWorkPersonalTerminalRecord,
	resolveWorkPersonalTerminalTarget,
	type WorkPersonalTerminalDriver,
	type WorkPersonalTerminalRecord,
} from "@/lib/work/workPersonalTerminal";
import { createWorkPersonalTerminalStore } from "@/lib/work/workPersonalTerminalStore";
import { managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import type { Agent, Project, SshHostConfig } from "@/types";

const localProject: Project = {
	id: "proj-local",
	name: "dure",
	kind: "local",
	path: "/tmp/dure",
	isRepo: true,
};

const sshHost: SshHostConfig = {
	id: "ssh-dev",
	name: "Dev Server",
	host: "dev.example.com",
	port: 22,
	user: "dev",
	auth: "auto",
};

const remoteProject: Project = {
	id: "proj-remote",
	name: "dure-remote",
	kind: "ssh",
	sshHostId: sshHost.id,
	path: "/srv/dure",
	isRepo: true,
};

const localAgent: Agent = {
	id: "shared-agent",
	name: "login-fix",
	provider: "claude",
	projectId: localProject.id,
	sessionId: "agent-sess-local",
	sessionKind: "pty",
	worktreePath: "/tmp/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
	runtimeBinding: managedBindingFixture({
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		sessionId: "agent-sess-local",
	}),
};

const remoteAgent: Agent = {
	id: "shared-agent",
	name: "login-fix",
	provider: "claude",
	projectId: remoteProject.id,
	sessionId: "agent-sess-remote",
	sessionKind: "pty",
	worktreePath: "/srv/dure/.worktrees/login-fix",
	branch: "agent/login-fix",
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: sshHost.id,
		backendProfileId: sshHost.id,
		sessionId: "agent-sess-remote",
		workspaceId: "ws-remote",
		createIdempotencyKey: "create-agent-remote",
		commandBridgeNonce: "nonce-agent-remote",
	},
};

function createDeferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason?: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

function makeDriver() {
	let localSeq = 0;
	let remoteSeq = 0;
	const createLocal = vi.fn(
		async ({ cwd, sessionId }: { cwd: string; sessionId: string }) => {
			localSeq += 1;
			const resolvedSessionId = `${sessionId}-${localSeq}`;
			const stopFence = stopFenceFixture({
				terminalEpoch: `epoch-${localSeq}`,
			});
			return {
				sessionId: resolvedSessionId,
				workspaceId: "local-shell",
				cwd,
				binding: {
					...hmuxManagedBinding(resolvedSessionId, "local-shell"),
					createIdempotencyKey: `shell_${resolvedSessionId}`,
					stopFence,
				},
			};
		},
	);
	const createRemote = vi.fn(
		async ({
			hostId,
			cwd,
		}: {
			hostId: string;
			cwd: string;
			ownerId: string;
		}) => {
			remoteSeq += 1;
			const sessionId = `remote-shell-${remoteSeq}`;
			const workspaceId = `ws-remote-shell-${remoteSeq}`;
			return {
				sessionId,
				workspaceId,
				cwd,
				binding: remoteHmuxStandaloneBinding(
					sessionId,
					workspaceId,
					hostId,
					`bridge-${remoteSeq}`,
				),
				hostName: sshHost.name,
			};
		},
	);
	const endShell = vi.fn(
		async (
			_record: WorkPersonalTerminalRecord,
			_sshHosts: readonly SshHostConfig[],
		) => {},
	);
	const driver: WorkPersonalTerminalDriver = {
		createLocal,
		createRemote,
		endShell,
	};
	return { driver, createLocal, createRemote, endShell };
}

describe("workPersonalTerminal target resolution and validation", () => {
	it("resolves local and SSH checkouts without ever falling back to local for a server", () => {
		expect(
			resolveWorkPersonalTerminalTarget({
				agent: localAgent,
				project: localProject,
				sshHosts: [sshHost],
				backendProfileId: "local",
			}),
		).toEqual({
			source: "local",
			computerName: t("common.backend.thisComputer"),
			cwd: localAgent.worktreePath,
		});

		expect(
			resolveWorkPersonalTerminalTarget({
				agent: remoteAgent,
				project: remoteProject,
				sshHosts: [sshHost],
				backendProfileId: sshHost.id,
			}),
		).toEqual({
			source: "ssh",
			hostId: sshHost.id,
			computerName: sshHost.name,
			cwd: remoteAgent.worktreePath,
		});

		// Missing SSH host marks route unavailable on that server — never local.
		expect(
			resolveWorkPersonalTerminalTarget({
				agent: remoteAgent,
				project: remoteProject,
				sshHosts: [],
				backendProfileId: sshHost.id,
			}),
		).toEqual({
			source: "ssh",
			hostId: sshHost.id,
			computerName: sshHost.id,
			cwd: remoteAgent.worktreePath,
			routeUnavailable: true,
		});

		// Conflicting binding/project host is rejected.
		expect(
			resolveWorkPersonalTerminalTarget({
				agent: {
					...remoteAgent,
					runtimeBinding: managedBindingFixture({
						source: "local",
						hostId: "local",
						sessionId: "agent-sess-local",
					}),
				},
				project: remoteProject,
				sshHosts: [sshHost],
			}),
		).toBeUndefined();

		// Mismatched row backendProfileId vs agent's binding profile is rejected.
		expect(
			resolveWorkPersonalTerminalTarget({
				agent: remoteAgent,
				project: remoteProject,
				sshHosts: [sshHost],
				backendProfileId: "local",
			}),
		).toBeUndefined();
	});

	it("rejects damaged or cross-computer persisted bindings", () => {
		const localBinding = hmuxStandaloneBinding("shell-1", "ws-1");
		expect(
			parseWorkPersonalTerminalRecord("ssh-dev\na", {
				source: "ssh",
				hostId: "ssh-dev",
				computerName: "Dev Server",
				cwd: "/srv/dure",
				ownerId: "owner-1",
				sessionId: "shell-1",
				workspaceId: "ws-1",
				binding: localBinding,
			}),
		).toBeUndefined();
	});
});

describe("createWorkPersonalTerminalStore", () => {
	beforeEach(() => {
		localStorage.clear();
	});

	it("creates separate shells per (backend, agent) and reattaches without creating a second shell", async () => {
		const { driver, createLocal, createRemote } = makeDriver();
		const store = createWorkPersonalTerminalStore({
			storage: localStorage,
			driver,
			readSshHosts: () => [sshHost],
		});
		const localKey = agentKey("local", "shared-agent");
		const remoteKey = agentKey(sshHost.id, "shared-agent");

		const firstLocal = await store.getState().open(localKey, {
			source: "local",
			computerName: "This computer",
			cwd: localAgent.worktreePath,
		});
		const secondLocal = await store.getState().open(localKey, {
			source: "local",
			computerName: "This computer",
			cwd: localAgent.worktreePath,
		});
		const firstRemote = await store.getState().open(remoteKey, {
			source: "ssh",
			hostId: sshHost.id,
			computerName: sshHost.name,
			cwd: remoteAgent.worktreePath,
		});

		expect(firstLocal?.sessionId).toBeTruthy();
		expect(firstLocal?.sessionId).not.toBe(localAgent.sessionId);
		expect(secondLocal).toEqual(firstLocal);
		expect(createLocal).toHaveBeenCalledTimes(1);
		expect(firstRemote?.source).toBe("ssh");
		expect(firstRemote?.hostId).toBe(sshHost.id);
		expect(firstRemote?.sessionId).not.toBe(firstLocal?.sessionId);
		expect(createRemote).toHaveBeenCalledTimes(1);

		// Restoring from storage remembers both shells and reattaches without creating.
		const restored = createWorkPersonalTerminalStore({
			storage: localStorage,
			driver,
			readSshHosts: () => [sshHost],
		});
		expect(restored.getState().records.get(localKey)?.sessionId).toBe(
			firstLocal?.sessionId,
		);
		expect(restored.getState().records.get(remoteKey)?.sessionId).toBe(
			firstRemote?.sessionId,
		);
		await restored.getState().open(localKey, {
			source: "local",
			computerName: "This computer",
			cwd: localAgent.worktreePath,
		});
		expect(createLocal).toHaveBeenCalledTimes(1);
	});

	it("coalesces concurrent opens and discards + cleans up a late response after explicit end", async () => {
		const deferred = createDeferred<{
			sessionId: string;
			workspaceId: string;
			cwd: string;
			binding: ReturnType<typeof hmuxStandaloneBinding>;
		}>();
		const { driver, endShell } = makeDriver();
		driver.createLocal = vi.fn(() => deferred.promise);

		const store = createWorkPersonalTerminalStore({
			driver,
			readSshHosts: () => [],
		});
		const rowKey = agentKey("local", "agent-a");
		const target = {
			source: "local" as const,
			computerName: "This computer",
			cwd: "/tmp/dure",
		};

		const p1 = store.getState().open(rowKey, target);
		const p2 = store.getState().open(rowKey, target);
		expect(p1).toBe(p2);
		expect(driver.createLocal).toHaveBeenCalledTimes(1);

		// User explicitly ends before the creation resolves.
		await store.getState().end(rowKey);
		expect(store.getState().creating.has(rowKey)).toBe(false);

		// Late creation response arrives: must be discarded and compensated.
		deferred.resolve({
			sessionId: "orphan-shell",
			workspaceId: "ws-orphan",
			cwd: "/tmp/dure",
			binding: hmuxStandaloneBinding("orphan-shell", "ws-orphan"),
		});
		expect(await p1).toBeUndefined();
		expect(store.getState().records.has(rowKey)).toBe(false);
		expect(endShell).toHaveBeenCalledTimes(1);
		expect(endShell.mock.calls[0]?.[0].sessionId).toBe("orphan-shell");
	});

	it("keeps original server identity on route drop and never opens a local fallback on recovery", async () => {
		let hosts: SshHostConfig[] = [sshHost];
		const { driver, createLocal, createRemote } = makeDriver();
		const store = createWorkPersonalTerminalStore({
			storage: localStorage,
			driver,
			readSshHosts: () => hosts,
		});
		const remoteKey = agentKey(sshHost.id, "shared-agent");

		const created = await store.getState().open(remoteKey, {
			source: "ssh",
			hostId: sshHost.id,
			computerName: sshHost.name,
			cwd: remoteAgent.worktreePath,
		});
		expect(created?.sessionId).toBe("remote-shell-1");

		// Update working directory as user cds inside the personal shell.
		store
			.getState()
			.updateWorkingDirectory(
				remoteKey,
				"remote-shell-1",
				"/srv/dure/.worktrees/login-fix/packages/app",
			);

		// SSH route drops / host disappears: original session identity stays intact,
		// and recovery refuses to open a local shell.
		hosts = [];
		await expect(store.getState().recover(remoteKey)).rejects.toThrow(
			sshHost.name,
		);
		expect(createLocal).not.toHaveBeenCalled();
		expect(store.getState().records.get(remoteKey)?.sessionId).toBe(
			"remote-shell-1",
		);
		expect(store.getState().records.get(remoteKey)?.hostId).toBe(sshHost.id);

		// Once the original server returns, recovery creates a replacement on that
		// exact server in the personal shell's latest directory.
		hosts = [sshHost];
		const recovered = await store.getState().recover(remoteKey);
		expect(recovered?.sessionId).toBe("remote-shell-2");
		expect(recovered?.hostId).toBe(sshHost.id);
		expect(createRemote).toHaveBeenLastCalledWith(
			expect.objectContaining({
				hostId: sshHost.id,
				cwd: "/srv/dure/.worktrees/login-fix/packages/app",
			}),
		);
		expect(createLocal).not.toHaveBeenCalled();
	});

	it("explicitly ends only the personal shell and guards against touching the agent session", async () => {
		const { driver, endShell } = makeDriver();
		const store = createWorkPersonalTerminalStore({
			storage: localStorage,
			driver,
			readSshHosts: () => [],
		});
		const rowKey = agentKey("local", localAgent.id);

		const created = await store.getState().open(rowKey, {
			source: "local",
			computerName: "This computer",
			cwd: localAgent.worktreePath,
		});
		const pendingStop = createDeferred<void>();
		endShell.mockImplementationOnce(() => pendingStop.promise);
		const endingPromise = store.getState().end(rowKey, {
			guardAgentSessionId: localAgent.sessionId,
		});
		// Record detaches immediately so TerminalView unmounts before stop settles.
		expect(store.getState().records.has(rowKey)).toBe(false);
		expect(store.getState().ending.has(rowKey)).toBe(true);
		pendingStop.resolve();
		await endingPromise;
		expect(endShell).toHaveBeenCalledTimes(1);
		expect(endShell.mock.calls[0]?.[0].sessionId).toBe(created?.sessionId);
		expect(endShell.mock.calls[0]?.[0].sessionId).not.toBe(
			localAgent.sessionId,
		);
		expect(store.getState().ending.has(rowKey)).toBe(false);
	});
});
