import { describe, expect, it, vi } from "vitest";
import { rereadRunOnConflict } from "@/lib/agents/runRuntimeReread";
import {
	presentStructuredRun,
	presentStructuredRunInBackground,
	projectStructuredRunAgent,
	type StructuredRunPresentationDependencies,
} from "@/lib/agents/structuredRunPresentation";
import type { CliManagedRunPresentationState } from "@/lib/cli/managedRunPresentationModel";
import type { DureStructuredAgentRunResultV1 } from "@/lib/ipc/dureAgentRun";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { WORKER_COLUMN_FULL } from "@/lib/workspace/dock/workerColumnPlacement";
import type { Project } from "@/types";

const project: Project = {
	id: "project-1",
	name: "Project",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

const run: DureStructuredAgentRunResultV1 = {
	schemaVersion: 1,
	backend: { id: "dure-local", generation: "generation-1" },
	operationId: "spawn-1",
	agentId: "agent-1",
	agentName: "claude-chat-1",
	projectId: "project-1",
	providerId: "claude",
	executionProfile: { kind: "provider_default" },
	providerConversationRef: null,
	workspaceId: "workspace-1",
	worktree: { kind: "project_root" },
	permissionMode: "default",
	interactionProfile: "structured_protocol",
	backendProfileId: "local",
	interactionSessionId: "interaction-1",
};

function state(): CliManagedRunPresentationState {
	return {
		agents: [],
		projects: [project],
		sshHosts: [],
		spaces: [],
		agentActivity: {},
		sessionCwd: {},
		stats: { agentsStarted: 0, prsCreated: 0, activeMs: 0, since: 0 },
	};
}

describe("projectStructuredRunAgent", () => {
	it("projects the backend-owned Chat profile without a Terminal binding", () => {
		const projected = projectStructuredRunAgent(state(), run, project);

		expect(projected.agent).toMatchObject({
			id: "agent-1",
			canonicalSpawn: {
				schemaVersion: 1,
				backendProfileId: "local",
				operationId: "spawn-1",
			},
			sessionId: "agent-1",
			started: true,
			executionProfile: { kind: "provider_default" },
			interactionProfile: {
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-1",
			},
		});
		expect(projected.agent.runtimeBinding).toBeUndefined();
		expect(projected.patch.sessionCwd).toEqual({ "agent-1": "/repo" });
	});

	it("records a Chat worker's parent with the lead that owns that Session", () => {
		const lead = {
			id: "agent-lead",
			name: "lead",
			provider: "claude" as const,
			projectId: project.id,
			worktreePath: project.path,
			branch: "main",
			sessionId: "session-lead",
			sessionKind: "pty" as const,
			runtimeBinding: {
				schemaVersion: 1 as const,
				runtime: "hmux_managed_v1" as const,
				source: "local" as const,
				hostId: "local" as const,
				sessionId: "session-lead",
				workspaceId: "workspace-1",
			},
		};
		const parent = { sessionId: "session-lead", workspaceId: "workspace-1" };
		const projected = projectStructuredRunAgent(
			{ ...state(), agents: [lead] },
			run,
			project,
			undefined,
			parent,
		);
		expect(projected.agent.runParent).toEqual({
			...parent,
			leadAgentId: "agent-lead",
		});
		expect(projectStructuredRunAgent(state(), run, project).agent.runParent).toBeUndefined();
	});

	it("keeps when the Run started on the Agent it records, and no time where none is given", () => {
		const made = projectStructuredRunAgent(state(), run, project, undefined, undefined, 1_700_000_000_000);
		expect(made.agent.startedAtMs).toBe(1_700_000_000_000);
		expect(Object.keys(projectStructuredRunAgent(state(), run, project).agent)).not.toContain("startedAtMs");
	});

	it("moves a Chat agent kept by its place into its project once the app has it (#3622)", () => {
		const place: Project = { id: run.agentId, name: "", path: project.path, kind: "local", isRepo: false };
		const kept = projectStructuredRunAgent(state(), run, place).agent;
		expect(kept.projectId).toBe(kept.id);
		const moved = projectStructuredRunAgent({ ...state(), agents: [kept] }, run, project);
		expect(moved).toMatchObject({ outcome: "reused", agent: { ...kept, projectId: project.id } });
		// One in a project of the app stays there.
		expect(() =>
			projectStructuredRunAgent({ ...state(), agents: [moved.agent] }, run, { ...project, id: "project-2" }),
		).toThrow(expect.objectContaining({ code: "client_agent_identity_conflict" }));
	});

	it("converges the same interaction and preserves its pinned credential", () => {
		const credentialRun: DureStructuredAgentRunResultV1 = {
			...run,
			executionProfile: {
				kind: "credential_reference",
				reference_id: "acc-work",
				credential_generation: "credential-v1",
			},
		};
		const first = projectStructuredRunAgent(state(), credentialRun, project);
		const next = state();
		next.agents = [first.agent];

		const replay = projectStructuredRunAgent(next, credentialRun, project);

		expect(replay.outcome).toBe("reused");
		expect(replay.agent).toMatchObject({
			canonicalSpawn: {
				backendProfileId: "local",
				operationId: "spawn-1",
			},
			accountId: "acc-work",
			credentialId: "acc-work",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "acc-work",
				credential_generation: "credential-v1",
			},
		});
	});

	it("reuses a Chat whose conversation it learned after presenting it (#2905)", () => {
		const first = projectStructuredRunAgent(state(), run, project);
		const next = state();
		next.agents = [{ ...first.agent, conversationId: "thread-1" }];

		const reopened = projectStructuredRunAgent(next, run, project);

		expect(reopened.outcome).toBe("reused");
		expect(reopened.agent.conversationId).toBe("thread-1");
	});

	it("backfills legacy projection provenance but refuses another spawn", () => {
		const first = projectStructuredRunAgent(state(), run, project);
		const { canonicalSpawn: _canonicalSpawn, ...legacy } = first.agent;
		const legacyState = state();
		legacyState.agents = [legacy];

		const backfilled = projectStructuredRunAgent(legacyState, run, project);
		expect(backfilled.agent.canonicalSpawn).toEqual({
			schemaVersion: 1,
			backendProfileId: "local",
			operationId: "spawn-1",
		});

		const successorState = state();
		successorState.agents = [backfilled.agent];
		expect(() =>
			projectStructuredRunAgent(
				successorState,
				{ ...run, operationId: "spawn-2" },
				project,
			),
		).toThrow("structured Agent identity");
	});

	it("keeps a Chat Run that reuses another Agent's name in the project", () => {
		const nameOwner = projectStructuredRunAgent(
			state(),
			{
				...run,
				agentId: "agent-first",
				operationId: "spawn-first",
				interactionSessionId: "interaction-first",
			},
			project,
		).agent;

		const projected = projectStructuredRunAgent(
			{ ...state(), agents: [nameOwner] },
			run,
			project,
		);

		expect(projected.outcome).toBe("created");
		expect(projected.agent).toMatchObject({
			id: "agent-1",
			name: run.agentName,
		});
		expect(projected.patch.agents).toEqual([nameOwner, projected.agent]);
	});

	it("projects the backend-owned dedicated worktree directory verbatim", () => {
		const projected = projectStructuredRunAgent(
			state(),
			{
				...run,
				worktree: {
					kind: "dedicated",
					branch: "agent/backend-name",
					directoryName: "backend-owned-directory",
				},
			},
			project,
		);

		expect(projected.agent.worktreePath).toBe(
			"/repo/.worktrees/backend-owned-directory",
		);
	});

	it("presents an exact resumed conversation in the source Agent's workspace", () => {
		const source = {
			...projectStructuredRunAgent(state(), run, project).agent,
			id: "agent-source",
			name: "source",
			worktreePath: "/repo/.worktrees/source",
			branch: "agent/source",
		};
		const current = state();
		current.agents = [source];

		const projected = projectStructuredRunAgent(
			current,
			{
				...run,
				agentId: "agent-history",
				interactionSessionId: "interaction-history",
				providerConversationRef: "threads/2026-08-30:turn_1",
				workspaceId: "workspace-source",
				worktree: {
					kind: "existing_workspace",
					sourceAgentId: source.id,
					rootPath: source.worktreePath,
				},
			},
			project,
		);

		expect(projected.agent).toMatchObject({
			id: "agent-history",
			worktreePath: source.worktreePath,
			branch: source.branch,
			conversationId: "threads/2026-08-30:turn_1",
			interactionProfile: { kind: "structured_protocol" },
		});
	});

	it("reads a Chat moved outside this app from its backend once, then opens it (#2905)", async () => {
		const destination: Project = {
			...project,
			id: "project-2",
			path: "/destination",
		};
		const listed = projectStructuredRunAgent(state(), run, project).agent;
		let current: CliManagedRunPresentationState = {
			...state(),
			projects: [project, destination],
			agents: [listed],
		};
		const inspect = vi.fn(
			async () =>
				({ state: "stable" }) as DureAgentRuntimeProjectionInspectResultV1,
		);
		// The backend's record of the move, as the shared runtime writer applies it.
		const writeMove = vi.fn().mockImplementation(() => {
			current = {
				...current,
				agents: [
					{
						...listed,
						projectId: destination.id,
						worktreePath: destination.path,
					},
				],
			};
		});
		const dependencies: StructuredRunPresentationDependencies = {
			windowLabel: () => "main",
			readState: () => current,
			setState: (producer) => {
				current = { ...current, ...producer(current) };
			},
			ensureProject: vi.fn(async () => destination),
			refreshRuntime: (moved, projectRun) =>
				rereadRunOnConflict(moved, projectRun, {
					readAgents: () => current.agents,
					inspect,
					project: writeMove,
				}),
			requestSpaceMount: vi.fn(),
			waitForSpace: vi.fn(async () => ({})),
			resolveReference: vi.fn(),
			openAgent: vi.fn(() => "presented-pane"),
		};
		const moved = { ...run, projectId: "project-2" };

		const agent = await presentStructuredRunInBackground(
			moved,
			{ projectPath: destination.path },
			dependencies,
		);

		expect(inspect).toHaveBeenCalledWith({
			agentId: run.agentId,
			backendProfileId: run.backendProfileId,
		});
		expect(writeMove).toHaveBeenCalledTimes(1);
		expect(agent).toMatchObject({
			id: run.agentId,
			projectId: destination.id,
			worktreePath: destination.path,
		});
		expect(current.agents).toHaveLength(1);

		// A record the backend doesn't bring up to date is still refused.
		current = { ...current, agents: [listed] };
		writeMove.mockImplementation(() => {});
		await expect(
			presentStructuredRunInBackground(
				moved,
				{ projectPath: destination.path },
				dependencies,
			),
		).rejects.toMatchObject({ code: "client_agent_identity_conflict" });
		expect(inspect).toHaveBeenCalledTimes(2);
	});

	it("projects an SSH Chat run onto the uniquely mapped remote project", async () => {
		const remoteProject: Project = {
			...project,
			id: "project-remote",
			path: "/srv/repo",
			kind: "ssh",
			sshHostId: "registered-host",
		};
		let current: CliManagedRunPresentationState = {
			...state(),
			projects: [remoteProject],
			sshHosts: [
				{
					id: "registered-host",
					name: "Remote",
					host: "dev.example.test",
					port: 2222,
					user: "dev",
					auth: "auto",
				},
			],
		};
		const ensureProject = vi.fn(async () => remoteProject);
		const dependencies: StructuredRunPresentationDependencies = {
			windowLabel: () => "main",
			readState: () => current,
			setState: (producer) => {
				current = { ...current, ...producer(current) };
			},
			ensureProject,
			requestSpaceMount: vi.fn(),
			waitForSpace: vi.fn(async () => ({})),
			resolveReference: vi.fn(),
			openAgent: vi.fn(() => "presented-pane"),
		};

		const agent = await presentStructuredRunInBackground(
			{
				...run,
				projectId: remoteProject.id,
				backendProfileId: "remote-a",
			},
			{
				projectPath: remoteProject.path,
				executionTarget: {
					source: "ssh",
					hostId: "remote-a",
					remote: { host: "dev.example.test", port: 2222, user: "dev" },
				},
			},
			dependencies,
		);

		expect(ensureProject).toHaveBeenCalledWith(
			remoteProject.path,
			remoteProject.sshHostId,
		);
		expect(agent).toMatchObject({
			projectId: remoteProject.id,
			sessionKind: "ssh",
			interactionProfile: { backendProfileId: "remote-a" },
		});
	});

	it("marks an ended Chat Run as exited without incrementing agentsStarted", async () => {
		let current: CliManagedRunPresentationState = state();
		const dependencies: StructuredRunPresentationDependencies = {
			windowLabel: () => "main",
			readState: () => current,
			setState: (producer) => {
				current = { ...current, ...producer(current) };
			},
			ensureProject: vi.fn(async () => project),
			requestSpaceMount: vi.fn(),
			waitForSpace: vi.fn(async () => ({})),
			resolveReference: vi.fn(),
			openAgent: vi.fn(() => "presented-pane"),
		};

		const agent = await presentStructuredRunInBackground(
			{ ...run, providerConversationRef: "conversation-stopped-chat" },
			{ projectPath: project.path, ended: true },
			dependencies,
		);

		expect(agent).toMatchObject({
			id: run.agentId,
			conversationId: "conversation-stopped-chat",
		});
		expect(current.agentActivity[run.agentId]).toBe("exited");
		expect(current.stats.agentsStarted).toBe(0);
	});
});

describe("presentStructuredRun", () => {
	it.each([
		["win-1791187000000-0", "presented-pane"],
		["win-popout-space-1", null],
	])(
		"presents a normal Space only from a full desktop window: %s",
		async (windowLabel, panelId) => {
			let current: CliManagedRunPresentationState = {
				...state(),
				spaces: [{ id: "space-1", name: "Build" }],
			};
			const openAgent = vi.fn(() => "presented-pane");
			const dependencies: StructuredRunPresentationDependencies = {
				windowLabel: () => windowLabel,
				readState: () => current,
				setState: (producer) => {
					current = { ...current, ...producer(current) };
				},
				ensureProject: vi.fn(async () => project),
				requestSpaceMount: vi.fn(),
				waitForSpace: vi.fn(async () => ({})),
				resolveReference: vi.fn(),
				openAgent,
			};
			const presentation = presentStructuredRun(
				run,
				{ projectPath: project.path, spaceId: "space-1", windowLabel },
				dependencies,
			);

			if (panelId) {
				expect((await presentation).pane?.panelId).toBe(panelId);
			} else {
				await expect(presentation).rejects.toThrow(
					"structured Agent target Space moved before presentation",
				);
				expect(openAgent).not.toHaveBeenCalled();
			}
		},
	);

	it.each([
		["opens a pane for a Chat moved outside this app once it has read the backend", false],
		["refuses it when its Space moved to another window during the read", true],
	])("%s (#2905)", async (_, spaceMoves) => {
		const destination: Project = {
			...project,
			id: "project-2",
			path: "/destination",
		};
		const listed = projectStructuredRunAgent(state(), run, project).agent;
		let current: CliManagedRunPresentationState = {
			...state(),
			projects: [project, destination],
			spaces: [{ id: "space-1", name: "Build" }],
			agents: [listed],
		};
		let windowLabel = "main";
		const inspect = vi.fn(async () => {
			if (spaceMoves) windowLabel = "win-popout-space-1";
			return { state: "stable" } as DureAgentRuntimeProjectionInspectResultV1;
		});
		const openAgent = vi.fn(() => "presented-pane");
		const dependencies: StructuredRunPresentationDependencies = {
			windowLabel: () => windowLabel,
			readState: () => current,
			setState: (producer) => {
				current = { ...current, ...producer(current) };
			},
			ensureProject: vi.fn(async () => destination),
			refreshRuntime: (moved, projectRun) =>
				rereadRunOnConflict(moved, projectRun, {
					readAgents: () => current.agents,
					inspect,
					// The backend's record of the move, as the shared writer applies it.
					project: vi.fn().mockImplementation(() => {
						current = {
							...current,
							agents: [
								{
									...listed,
									projectId: destination.id,
									worktreePath: destination.path,
								},
							],
						};
					}),
				}),
			requestSpaceMount: vi.fn(),
			waitForSpace: vi.fn(async () => ({})),
			resolveReference: vi.fn(),
			openAgent,
		};

		const presented = presentStructuredRun(
			{ ...run, projectId: destination.id },
			{
				projectPath: destination.path,
				spaceId: "space-1",
				windowLabel: "main",
			},
			dependencies,
		);

		if (spaceMoves) {
			await expect(presented).rejects.toMatchObject({
				code: "client_space_window_changed",
			});
			expect(openAgent).not.toHaveBeenCalled();
		} else {
			await expect(presented).resolves.toMatchObject({
				pane: { panelId: "presented-pane", outcome: "reused" },
			});
			expect(openAgent).toHaveBeenCalledWith(
				"space-1",
				expect.objectContaining({
					id: run.agentId,
					projectId: destination.id,
					worktreePath: destination.path,
				}),
				undefined,
				undefined,
				"always",
			);
		}
		expect(inspect).toHaveBeenCalledOnce();
	});

	it("keeps the resumed workspace snapshot when the source is removed while the Space mounts", async () => {
		const source = {
			...projectStructuredRunAgent(state(), run, project).agent,
			id: "agent-source",
			name: "source",
			worktreePath: "/repo/.worktrees/source",
			branch: "agent/source",
		};
		let current: CliManagedRunPresentationState = {
			...state(),
			agents: [source],
			spaces: [{ id: "space-1", name: "Build" }],
		};
		const openAgent = vi.fn(() => "presented-pane");
		const dependencies: StructuredRunPresentationDependencies = {
			windowLabel: () => "main",
			readState: () => current,
			setState: (producer) => {
				current = { ...current, ...producer(current) };
			},
			ensureProject: vi.fn(async () => project),
			requestSpaceMount: vi.fn(),
			waitForSpace: vi.fn(async () => {
				current = { ...current, agents: [] };
				return {};
			}),
			resolveReference: vi.fn(),
			openAgent,
		};
		const resumed = {
			...run,
			agentId: "agent-history",
			interactionSessionId: "interaction-history",
			workspaceId: "workspace-source",
			worktree: {
				kind: "existing_workspace" as const,
				sourceAgentId: source.id,
				rootPath: source.worktreePath,
			},
		};

		const presented = await presentStructuredRun(
			resumed,
			{
				projectPath: project.path,
				spaceId: "space-1",
				windowLabel: "main",
			},
			dependencies,
		);
		expect(presented.pane?.panelId).toBe("presented-pane");

		expect(openAgent).toHaveBeenCalledWith(
			"space-1",
			expect.objectContaining({
				id: resumed.agentId,
				worktreePath: source.worktreePath,
				branch: source.branch,
			}),
			undefined,
			undefined,
			"always",
		);
	});

	it("projects a Chat worker its lead's column has no readable cell for, with no pane", async () => {
		let current: CliManagedRunPresentationState = {
			...state(),
			spaces: [{ id: "space-1", name: "Build" }],
		};
		const openAgent = vi.fn<StructuredRunPresentationDependencies["openAgent"]>(
			() => WORKER_COLUMN_FULL,
		);
		const presented = await presentStructuredRun(
			run,
			{
				projectPath: project.path,
				spaceId: "space-1",
				windowLabel: "main",
				workerColumnFloor: true,
			},
			{
				windowLabel: () => "main",
				readState: () => current,
				setState: (producer) => {
					current = { ...current, ...producer(current) };
				},
				ensureProject: vi.fn(async () => project),
				requestSpaceMount: vi.fn(),
				waitForSpace: vi.fn(async () => ({})),
				resolveReference: vi.fn(),
				openAgent,
			},
		);

		expect(presented).toEqual({
			ok: true,
			reason: "worker_column_full",
			agent: {
				agentId: run.agentId,
				interactionSessionId: run.interactionSessionId,
			},
		});
		expect(openAgent).toHaveBeenCalledWith(
			"space-1",
			expect.objectContaining({ id: run.agentId }),
			undefined,
			undefined,
			"readable",
		);
		expect(current.agents).toEqual([
			expect.objectContaining({ id: run.agentId }),
		]);
	});

	it("commits one lead's concurrent Chat workers in start order", async () => {
		let current: CliManagedRunPresentationState = {
			...state(),
			spaces: [{ id: "space-1", name: "Build" }],
		};
		let releaseFirst!: () => void;
		const firstMounted = new Promise<void>((resolve) => {
			releaseFirst = resolve;
		});
		let mounts = 0;
		const openAgent = vi.fn(() => "presented-pane");
		const dependencies: StructuredRunPresentationDependencies = {
			windowLabel: () => "main",
			readState: () => current,
			setState: (producer) => {
				current = { ...current, ...producer(current) };
			},
			ensureProject: vi.fn(async () => project),
			requestSpaceMount: vi.fn(),
			// The earlier-started worker's Space mount resolves last.
			waitForSpace: vi.fn(async () => {
				if (mounts++ === 0) await firstMounted;
				return {};
			}),
			resolveReference: vi.fn(),
			openAgent,
		};
		const parent = { sessionId: "session-lead", workspaceId: "workspace-1" };
		const worker = (name: string, startedAtMs: number) =>
			presentStructuredRun(
				{
					...run,
					operationId: `spawn-${name}`,
					agentId: `agent-${name}`,
					agentName: name,
					interactionSessionId: `interaction-${name}`,
				},
				{
					projectPath: project.path,
					spaceId: "space-1",
					windowLabel: "main",
					parent,
					startedAtMs,
				},
				dependencies,
			);
		const first = worker("work-1", 1_000);
		const second = worker("work-2", 2_000);
		await vi.waitFor(() =>
			expect(dependencies.ensureProject).toHaveBeenCalled(),
		);
		releaseFirst();
		await Promise.all([first, second]);
		expect(
			openAgent.mock.calls.map(
				(call) => (call as unknown as [string, { name: string }])[1].name,
			),
		).toEqual(["work-1", "work-2"]);
	});

	it.each([false, true])(
		"uses adaptive caller placement unless a drop is explicit: %s",
		async (explicitDrop) => {
			let current: CliManagedRunPresentationState = {
				...state(),
				spaces: [{ id: "space-1", name: "Build" }],
			};
			const openAgent = vi.fn(() => "presented-pane");
			const resolveReference = vi.fn(async () => ({
				desktopId: "space-1",
				panelId: "caller-pane",
			}));
			const dependencies: StructuredRunPresentationDependencies = {
				windowLabel: () => "main",
				readState: () => current,
				setState: (producer) => {
					current = { ...current, ...producer(current) };
				},
				ensureProject: vi.fn(async () => project),
				requestSpaceMount: vi.fn(),
				waitForSpace: vi.fn(async () => ({})),
				resolveReference,
				openAgent,
			};
			const position = { floating: { x: 40, y: 60, width: 700 } };

			await presentStructuredRun(
				run,
				{
					projectPath: project.path,
					spaceId: "space-1",
					windowLabel: "main",
					referencePanelId: "caller-pane",
					position: explicitDrop ? position : undefined,
				},
				dependencies,
			);

			expect(openAgent).toHaveBeenCalledWith(
				"space-1",
				expect.objectContaining({ id: run.agentId }),
				explicitDrop ? position : undefined,
				explicitDrop ? undefined : "caller-pane",
				"always",
			);
			if (explicitDrop) expect(resolveReference).not.toHaveBeenCalled();
			else expect(resolveReference).toHaveBeenCalledWith("caller-pane");
		},
	);
});
