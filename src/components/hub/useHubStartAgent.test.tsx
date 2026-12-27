// @vitest-environment jsdom

import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent, Project, Space, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	isMainWindow: vi.fn(() => true),
	listen: vi.fn(),
	createSaga: vi.fn(),
	defaults: vi.fn(),
	runSaga: vi.fn(),
	receipt: vi.fn(),
	findSaga: vi.fn(),
	repoState: vi.fn(),
	report: vi.fn(),
	getDockview: vi.fn(() => ({}) as unknown),
	handlers: [] as Array<(event: { payload: unknown }) => void>,
}));

vi.mock("@/lib/workspace/window/windows", () => ({
	isMainWindow: mocks.isMainWindow,
}));
vi.mock("@tauri-apps/api/event", () => ({
	listen: (_name: string, handler: (event: { payload: unknown }) => void) => {
		mocks.handlers.push(handler);
		return mocks.listen(_name, handler);
	},
}));
vi.mock("@/lib/settings/providerLaunchDefaults", () => ({
	ensureProviderLaunchDefaultsProjection: mocks.defaults,
}));
vi.mock("@/lib/ipc/spawn", () => ({
	spawnJournal: {
		createSaga: mocks.createSaga,
		receipt: mocks.receipt,
		findByIdempotencyKey: mocks.findSaga,
	},
}));
vi.mock("@/lib/agents/repoBranchLoad", () => ({
	loadRepoBranchState: mocks.repoState,
}));
vi.mock("@/lib/sessions/launch/spawnSaga", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/sessions/launch/spawnSaga")>()),
	runSpawnSagaFromCli: mocks.runSaga,
	artifactIdFromReceipt: () => "agent-1",
}));
vi.mock("@/lib/ipc/system", () => ({ hubStartAgentResult: mocks.report }));
vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	getDockview: mocks.getDockview,
}));

import { useHubStartAgent } from "@/components/hub/useHubStartAgent";
import { buildLaunchOffer } from "@/lib/hub/launchOffer";
import { answerBy } from "@/lib/hub/roundTripDispatch";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { useStore } from "@/store";

const press = {
	request_id: "start-agent-1",
	answer_within_ms: 16_000,
	target_id: "s1 p1",
	kind_id: "claude",
	action_id: "act-1",
};

/** How long the saga is watched for a press that arrives at time 0. */
const WATCH_MS = answerBy(press, 0);

beforeEach(() => {
	mocks.handlers.length = 0;
	mocks.isMainWindow.mockReturnValue(true);
	mocks.listen.mockResolvedValue(() => {});
	mocks.createSaga.mockResolvedValue({ receiptId: "sp_1" });
	mocks.findSaga.mockResolvedValue(null);
	mocks.repoState.mockResolvedValue({ branches: [], worktrees: [] });
	mocks.defaults.mockResolvedValue(undefined);
	mocks.runSaga.mockResolvedValue(undefined);
	mocks.receipt.mockResolvedValue({ state: "succeeded", steps: [] });
	mocks.report.mockResolvedValue(true);
	useStore.setState({
		uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
		desktops: [{ id: "s1", name: "Main" }] as Space[],
		projects: [
			{
				id: "p1",
				name: "HebbianIDE",
				path: "~/dev/x",
				kind: "local",
				isRepo: true,
			},
		] as Project[],
		agents: [],
		skipPermissions: {},
		installedAgents: ["claude"],
		sshHosts: [],
	});
});

afterEach(() => {
	cleanup();
	vi.clearAllTimers();
	vi.useRealTimers();
	vi.clearAllMocks();
});

describe("useHubStartAgent", () => {
	it.each([true, false])(
		"loads the saved provider permission default before starting: bypass=%s",
		async (bypass) => {
			useStore.setState({
				installedAgents: ["codex"],
				skipPermissions: { codex: !bypass, claude: !bypass },
			});
			mocks.defaults.mockImplementationOnce(async () => {
				useStore.setState({
					skipPermissions: { codex: bypass, claude: !bypass },
				});
			});
			renderHook(() => useHubStartAgent());
			mocks.handlers[0]?.({ payload: { ...press, kind_id: "codex" } });
			await waitFor(() => expect(mocks.report).toHaveBeenCalled());
			expect(mocks.defaults).toHaveBeenCalledOnce();
			expect(mocks.createSaga).toHaveBeenCalledWith(
				expect.objectContaining({
					provider: "codex",
					permissionMode: bypass ? "skip-permissions" : "default",
				}),
				"hub-start:act-1",
			);
		},
	);

	/** #2823: a server's rows carry the ID of their repository's first copy,
	 * which is on this computer. The target says where a start goes. */
	it("starts on the server's copy that was pressed, not on the one its rows are listed under", async () => {
		const repositoryKey = "git.example/acme/atlas";
		const server = { id: "build", name: "build-server", host: "build.test", port: 22, user: "qa", auth: "auto" } as SshHostConfig;
		const projects = [
			{ id: "here", name: "atlas", path: "/work/atlas", kind: "local", isRepo: true, repositoryKey },
			{ id: "there", name: "atlas", path: "/srv/atlas", kind: "ssh", sshHostId: "build", isRepo: true, repositoryKey },
		] as Project[];
		useStore.setState({ projects, sshHosts: [server] });
		expect(projectIndexFor(projects).repositoryId("there")).toBe("here");
		const { targets } = buildLaunchOffer({
			spaces: useStore.getState().desktops, projects, kinds: ["claude"], installedKinds: ["claude"],
			sshHosts: [server], boxLabel: (project) => project.sshHostId ?? "this computer",
		});
		const pressed = targets.find((target) => target.box_label === "build");
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: { ...press, target_id: pressed?.id, use_worktree: false } });
		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		expect(mocks.createSaga.mock.calls.map(([request]) => request.project)).toEqual(["there"]);
	});

	it("does not start with a guessed permission when defaults cannot be loaded", async () => {
		mocks.defaults.mockRejectedValueOnce(
			new Error("provider defaults unavailable"),
		);
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });
		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({ started: false });
	});

	it.each(["aws", "tailscale"])(
		"starts a provider on the exact %s host without using the Mac inventory",
		async (hostId) => {
			useStore.setState({
				projects: [
					{
						id: "remote",
						name: "Remote",
						kind: "ssh",
						sshHostId: hostId,
						path: "/srv/qa",
						isRepo: true,
					},
				],
				sshHosts: [
					{
						id: hostId,
						name: hostId,
						host: `${hostId}.test`,
						port: 22,
						user: "qa",
						auth: "auto",
					},
				] as SshHostConfig[],
				installedAgents: [],
			});
			renderHook(() => useHubStartAgent());
			mocks.handlers[0]?.({
				payload: {
					...press,
					target_id: "s1 remote",
					kind_id: "qwen-code",
					use_worktree: false,
				},
			});
			await waitFor(() => expect(mocks.report).toHaveBeenCalled());
			expect(mocks.createSaga).toHaveBeenCalledWith(
				expect.objectContaining({
					project: "remote",
					provider: "qwen-code",
					useWorktree: false,
				}),
				"hub-start:act-1",
			);
			expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({ started: true });
			mocks.handlers[0]?.({
				payload: {
					...press,
					target_id: "s1 remote",
					kind_id: "qwen-code",
					use_worktree: false,
				},
			});
			await waitFor(() => expect(mocks.createSaga).toHaveBeenCalledTimes(2));
			expect(mocks.createSaga.mock.calls[1]).toEqual(
				mocks.createSaga.mock.calls[0],
			);
			await waitFor(() => expect(mocks.report).toHaveBeenCalledTimes(2));
		},
	);

	it.each(["qwen-code", "not-a-provider"])(
		"does not borrow remote eligibility for missing local provider %s",
		async (kindId) => {
			renderHook(() => useHubStartAgent());
			mocks.handlers[0]?.({
				payload: { ...press, kind_id: kindId, use_worktree: false },
			});
			await waitFor(() => expect(mocks.report).toHaveBeenCalled());
			expect(mocks.createSaga).not.toHaveBeenCalled();
			expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({
				started: false,
				code: "kind_missing",
			});
		},
	);

	it("refuses an explicit SSH worktree before creating a journal or pane", async () => {
		useStore.setState({
			projects: [
				{
					id: "remote",
					name: "Remote",
					kind: "ssh",
					sshHostId: "aws",
					path: "/srv/qa",
					isRepo: true,
				},
			],
			sshHosts: [
				{
					id: "aws",
					name: "AWS",
					host: "aws.test",
					port: 22,
					user: "qa",
					auth: "auto",
				},
			] as SshHostConfig[],
		});
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({
			payload: { ...press, target_id: "s1 remote", use_worktree: true },
		});
		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({
			started: false,
			code: "remote_worktree_unsupported",
		});
	});

	it("never substitutes another configured SSH host for a missing target host", async () => {
		useStore.setState({
			projects: [
				{
					id: "remote",
					name: "Remote",
					kind: "ssh",
					sshHostId: "aws",
					path: "/srv/qa",
					isRepo: true,
				},
			],
			sshHosts: [
				{
					id: "tailscale",
					name: "Tail",
					host: "tailscale.test",
					port: 22,
					user: "qa",
					auth: "auto",
				},
			] as SshHostConfig[],
		});
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({
			payload: { ...press, target_id: "s1 remote", use_worktree: false },
		});
		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({
			started: false,
			code: "target_missing",
		});
	});

	it("mounts an unmounted Space for a phone start without leaving the Work view", async () => {
		useStore.setState({ activeSpaceId: "other" });
		useWindowSidebarStore.getState().setTab("work");
		// The Space has no Dockview until making it active mounts it.
		mocks.getDockview.mockReturnValueOnce(undefined);
		try {
			renderHook(() => useHubStartAgent());
			mocks.handlers[0]?.({ payload: press });
			await waitFor(() => expect(mocks.createSaga).toHaveBeenCalledTimes(1));
			expect(useStore.getState().activeSpaceId).toBe("s1");
			expect(useWindowSidebarStore.getState().tab).toBe("work");
		} finally {
			useWindowSidebarStore.getState().setTab("spaces");
		}
	});

	it("runs the spawn saga for the seat that was pressed", async () => {
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });

		await waitFor(() => expect(mocks.createSaga).toHaveBeenCalledTimes(1));
		expect(mocks.createSaga.mock.calls[0]?.[0]).toMatchObject({
			project: "p1",
			provider: "claude",
			spaceId: "s1",
		});
		// The press's own name, so a retry rejoins this run instead of starting
		// a second agent.
		expect(mocks.createSaga.mock.calls[0]?.[1]).toBe("hub-start:act-1");
		await waitFor(() =>
			expect(mocks.report).toHaveBeenCalledWith(
				"start-agent-1",
				expect.objectContaining({ started: true, agentId: "agent-1" }),
			),
		);
	});

	/**
	 * This is the whole reason both halves of the feature sit on one window.
	 * The round trip settles on the first reply and discards the second — but
	 * discarding a reply does not undo the agent that reply was about.
	 */
	it("starts one agent when a popout window is open beside the main one", async () => {
		renderHook(() => useHubStartAgent());
		mocks.isMainWindow.mockReturnValue(false);
		renderHook(() => useHubStartAgent());

		for (const handler of mocks.handlers) handler({ payload: press });
		await waitFor(() => expect(mocks.createSaga).toHaveBeenCalledTimes(1));

		expect(mocks.handlers).toHaveLength(1);
		await waitFor(() => expect(mocks.report).toHaveBeenCalledTimes(1));
	});

	/**
	 * A retry arrives while the first run is still going: the idempotency key
	 * hands back the same receipt, and `runSpawnSagaFromCli` returns at once
	 * because that receipt is already being driven. Reading the receipt right
	 * then finds it mid-run — and reporting *that* as a failure puts "다시
	 * 고르기" in front of somebody whose agent is starting perfectly well,
	 * which is how one press becomes two agents.
	 */
	it("waits out a run already in flight instead of calling it a failure", async () => {
		const states = ["running", "running", "succeeded"];
		mocks.receipt.mockImplementation(async () => ({
			state: states.shift() ?? "succeeded",
			steps: [],
		}));
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });

		await waitFor(
			() =>
				expect(mocks.report).toHaveBeenCalledWith(
					"start-agent-1",
					expect.objectContaining({ started: true }),
				),
			{ timeout: 4000 },
		);
	});

	/**
	 * The watch gives up before the run does. Saying "failed" there would be a
	 * guess, and the phone reads a failure as an invitation to press again.
	 */
	it("says it does not know when the run outlives the watch", async () => {
		vi.useFakeTimers();
		mocks.receipt.mockResolvedValue({ state: "running", steps: [] });
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });

		await vi.advanceTimersByTimeAsync(WATCH_MS);
		expect(mocks.report).toHaveBeenCalledWith(
			"start-agent-1",
			expect.objectContaining({ started: false, code: "still_starting" }),
		);
	});

	it("answers the first press at the watch deadline while its saga keeps running", async () => {
		vi.useFakeTimers();
		let finishRun = () => {};
		mocks.runSaga.mockImplementationOnce(
			() =>
				new Promise<void>((resolve) => {
					finishRun = resolve;
				}),
		);
		mocks.receipt.mockResolvedValue({ state: "running", steps: [] });
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });

		try {
			await vi.advanceTimersByTimeAsync(WATCH_MS - 1);
			expect(mocks.runSaga).toHaveBeenCalledExactlyOnceWith({
				receiptId: "sp_1",
			});
			expect(mocks.report).not.toHaveBeenCalled();
			await vi.advanceTimersByTimeAsync(1);
			expect(mocks.report).toHaveBeenCalledExactlyOnceWith(
				"start-agent-1",
				expect.objectContaining({ started: false, code: "still_starting" }),
			);

			mocks.receipt.mockResolvedValue({ state: "succeeded", steps: [] });
			finishRun();
			await vi.advanceTimersByTimeAsync(0);
			expect(mocks.report).toHaveBeenCalledTimes(1);
			mocks.handlers[0]?.({
				payload: { ...press, request_id: "start-agent-retry" },
			});
			await vi.advanceTimersByTimeAsync(200);
			expect(mocks.createSaga).toHaveBeenCalledTimes(2);
			expect(mocks.createSaga.mock.calls[1]).toEqual(
				mocks.createSaga.mock.calls[0],
			);
			expect(mocks.runSaga).toHaveBeenNthCalledWith(2, { receiptId: "sp_1" });
			expect(mocks.report).toHaveBeenLastCalledWith(
				"start-agent-retry",
				expect.objectContaining({ started: true, agentId: "agent-1" }),
			);
		} finally {
			mocks.receipt.mockResolvedValue({ state: "succeeded", steps: [] });
			finishRun();
			await vi.advanceTimersByTimeAsync(0);
		}
	});

	it.each(["failed", "manual_intervention_required"])(
		"waits for a resumed %s receipt to reflect the current run",
		async (state) => {
			vi.useFakeTimers();
			let finishRun = () => {};
			mocks.runSaga.mockImplementationOnce(
				() =>
					new Promise<void>((resolve) => {
						finishRun = resolve;
					}),
			);
			mocks.receipt.mockResolvedValue({ state, steps: [] });
			renderHook(() => useHubStartAgent());
			mocks.handlers[0]?.({ payload: press });

			try {
				await vi.advanceTimersByTimeAsync(WATCH_MS - 200);
				expect(mocks.report).not.toHaveBeenCalled();
				expect(mocks.receipt).not.toHaveBeenCalled();
				mocks.receipt.mockResolvedValue({ state: "succeeded", steps: [] });
				finishRun();
				await vi.advanceTimersByTimeAsync(200);
				expect(mocks.report).toHaveBeenCalledExactlyOnceWith(
					"start-agent-1",
					expect.objectContaining({ started: true, agentId: "agent-1" }),
				);
				expect(mocks.runSaga).toHaveBeenCalledTimes(1);
			} finally {
				finishRun();
				await vi.advanceTimersByTimeAsync(200);
			}
		},
	);

	it.each([0, WATCH_MS])(
		"observes a runner rejection after %i ms without reporting twice",
		async (elapsed) => {
			vi.useFakeTimers();
			let rejectRun = (_error: Error) => {};
			mocks.runSaga.mockImplementationOnce(
				() =>
					new Promise<void>((_resolve, reject) => {
						rejectRun = reject;
					}),
			);
			mocks.receipt.mockResolvedValue({ state: "running", steps: [] });
			renderHook(() => useHubStartAgent());
			mocks.handlers[0]?.({ payload: press });

			await vi.advanceTimersByTimeAsync(elapsed);
			expect(mocks.report).toHaveBeenCalledTimes(elapsed === 0 ? 0 : 1);
			rejectRun(new Error("runner unavailable"));
			await vi.advanceTimersByTimeAsync(0);
			expect(mocks.report).toHaveBeenCalledExactlyOnceWith(
				"start-agent-1",
				expect.objectContaining({
					started: false,
					code: elapsed === 0 ? "failed" : "still_starting",
				}),
			);
			if (elapsed === 0) {
				expect(mocks.report.mock.calls[0]?.[1].detail).toContain(
					"runner unavailable",
				);
			}
		},
	);

	it("refuses a seat whose folder is gone rather than starting something else", async () => {
		useStore.setState({ projects: [] });
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });

		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		expect(mocks.createSaga).not.toHaveBeenCalled();
		expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({
			started: false,
			code: "target_missing",
		});
	});

	it("turns a failed saga into a refusal carrying the step that failed", async () => {
		mocks.receipt.mockResolvedValue({
			state: "failed",
			steps: [
				{
					step: "worktree",
					status: "failed",
					endedAt: 2,
					error: { code: "worktree_locked", message: "worktree is locked" },
				},
			],
		});
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: press });

		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({
			started: false,
			code: "failed",
		});
		expect(String(mocks.report.mock.calls[0]?.[1].detail)).toContain(
			"worktree is locked",
		);
	});
});

describe("a phone start without a typed branch", () => {
	const main = { path: "/repo", branch: "main", isMain: true };

	beforeEach(() => {
		useStore.setState({
			projects: [
				{ id: "p1", name: "repo", path: "/repo", kind: "local", isRepo: true },
			] as Project[],
		});
	});

	async function startFromPhone(over: Record<string, unknown> = {}) {
		renderHook(() => useHubStartAgent());
		mocks.handlers[0]?.({ payload: { ...press, ...over } });
		await waitFor(() => expect(mocks.report).toHaveBeenCalled());
		return mocks.createSaga.mock.calls[0]?.[0];
	}

	it("gives the saga the agent's name and the shared planner's plan", async () => {
		const request = await startFromPhone();
		expect(request).toMatchObject({ name: "claude-1", useWorktree: true });
		expect(request.worktreePlan).toEqual({
			branch: "agent/claude-1",
			worktreePath: "/repo/.worktrees/claude-1",
			action: "create-new-branch",
		});
	});

	it("skips the names the project's agents already have", async () => {
		useStore.setState({
			agents: [
				{ id: "a1", name: "claude-1", projectId: "p1" },
				{ id: "a2", name: "claude-2", projectId: "elsewhere" },
			] as Agent[],
		});
		const request = await startFromPhone();
		expect(request.name).toBe("claude-2");
		expect(request.worktreePlan.worktreePath).toBe("/repo/.worktrees/claude-2");
	});

	it("checks out a branch of that name that is in no worktree", async () => {
		mocks.repoState.mockResolvedValue({
			branches: [{ name: "agent/claude-1" }],
			worktrees: [main],
		});
		const request = await startFromPhone();
		expect(request.worktreePlan).toEqual({
			branch: "agent/claude-1",
			worktreePath: "/repo/.worktrees/claude-1",
			action: "checkout-existing-branch",
		});
	});

	it.each([
		{ holds: "agent/claude-1", action: "checkout-existing-branch" },
		{ holds: "renamed", action: "create-new-branch" },
	])(
		"leaves a taken folder that holds $holds to the saga's collision refusal",
		async ({ holds, action }) => {
			const path = "/repo/.worktrees/claude-1";
			mocks.repoState.mockResolvedValue({
				branches: [{ name: holds, checkedOutAt: path }],
				worktrees: [main, { path, branch: holds, isMain: false }],
			});
			const request = await startFromPhone();
			expect(request.worktreePlan).toEqual({
				branch: "agent/claude-1",
				worktreePath: path,
				action,
			});
		},
	);

	it.each([
		{ path: "/other", isMain: false, key: "scm.worktree.pathAlreadyLinked" },
		{
			path: "/repo",
			isMain: true,
			key: "scm.worktree.branchInPrimaryCheckout",
		},
	] as const)(
		"refuses with the planner's sentence when the branch is checked out at $path",
		async ({ path, isMain, key }) => {
			const branch = "agent/claude-1";
			mocks.repoState.mockResolvedValue({
				branches: [{ name: branch, checkedOutAt: path }],
				worktrees: isMain
					? [{ path, branch, isMain }]
					: [main, { path, branch, isMain }],
			});
			await startFromPhone();
			expect(mocks.createSaga).not.toHaveBeenCalled();
			expect(mocks.report.mock.calls[0]?.[1]).toEqual({
				started: false,
				code: "failed",
				detail: t("sessions.hubStartAgent.failed", {
					error: t(key, { path, branch }),
				}),
			});
		},
	);

	it("plans no worktree for an SSH project", async () => {
		useStore.setState({
			projects: [
				{
					id: "p1",
					name: "repo",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "aws",
					isRepo: true,
				},
			] as Project[],
			sshHosts: [
				{ id: "aws", name: "AWS", host: "aws.test", port: 22, user: "qa", auth: "auto" },
			] as SshHostConfig[],
		});
		const request = await startFromPhone({ use_worktree: false });
		expect(request).toMatchObject({ project: "p1", useWorktree: false });
		expect(request).not.toHaveProperty("worktreePlan");
		expect(request).not.toHaveProperty("name");
		expect(mocks.repoState).not.toHaveBeenCalled();
	});

	/** By the retry the first run's own worktree may hold the planned folder. */
	it.each([undefined, "feature"])(
		"rejoins the first run on a retry instead of planning again (branch %s)",
		async (branch) => {
			mocks.findSaga.mockResolvedValue({ receiptId: "sp_first" });
			await startFromPhone({ branch });
			expect(mocks.findSaga).toHaveBeenCalledWith("hub-start:act-1");
			expect(mocks.repoState).not.toHaveBeenCalled();
			expect(mocks.createSaga).not.toHaveBeenCalled();
			expect(mocks.runSaga).toHaveBeenCalledExactlyOnceWith({
				receiptId: "sp_first",
			});
			expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({ started: true });
		},
	);
});

it("refuses a stale Pro launch request after switching to Basic", async () => {
	useStore.setState({ installedAgents: ["gemini"] });
	renderHook(() => useHubStartAgent());
	useStore.setState({
		uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "basic" },
	});
	mocks.handlers[0]?.({
		payload: { ...press, kind_id: "gemini", use_worktree: false },
	});
	await waitFor(() => expect(mocks.report).toHaveBeenCalled());
	expect(mocks.createSaga).not.toHaveBeenCalled();
	expect(mocks.report.mock.calls[0]?.[1]).toMatchObject({
		started: false,
		code: "kind_missing",
	});
});
