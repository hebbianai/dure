import { afterEach, describe, expect, it, vi } from "vitest";
import { listUnlistedAgent } from "@/lib/agents/unlistedAgentListing";
import type { DirectConversation, DirectConversationsState } from "@/lib/team/direct/directConversations";
import { agentKey } from "@/lib/work/conversationList";
import { installWorkAgentListing } from "@/lib/work/workAgentListing";
import type { FailedStart, readStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { readWorkConversationList } from "@/lib/work/workRows";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

const project = { id: "app-project", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;
const started = {
	requestId: "request", agentId: "agent-a", name: "Review", profile: "local",
	conversation: "dm-a", seq: 1, place: "/repo",
};

const row: DirectConversation = {
	key: "local dm-a", source: { profile: "local" }, conversation: "dm-a", kind: "dm",
	with: [
		{ principal: "person", kind: "person" },
		{ principal: "agent", kind: "agent", agentId: "agent-a" },
	],
	newest: { seq: 1, atMs: 1, author: "person", text: "", files: 0 },
	lastReadSeq: 1, unread: 0, notSent: false,
};

function feed(...rows: DirectConversation[]) {
	let state: DirectConversationsState = {
		rows, sources: [{ profile: "local", state: "ready", notSent: [] }], unread: 0, asking: 0, more: false,
	};
	const listeners = new Set<() => void>();
	return {
		getState: () => state,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		change(patch: Partial<DirectConversationsState>) {
			state = { ...state, ...patch };
			for (const listener of listeners) listener();
		},
	};
}

const initial = useStore.getState();
let stop = () => {};
afterEach(() => {
	stop();
	useStore.setState(initial, true);
	useWorkNewStore.setState(useWorkNewStore.getInitialState(), true);
	useWorkConversationStore.setState(useWorkConversationStore.getInitialState(), true);
	useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	vi.useRealTimers();
});

it.each([
	{ order: "New", owned: false },
	{ order: "already listed", owned: false },
	{ order: "New", owned: true },
	{ order: "already listed", owned: true },
])("joins the running agent to the same Work row ($order, agent-owned folder: $owned)", async ({ order, owned }) => {
	const projects = owned ? [] : [project];
	const path = owned ? "/owned/review" : "/repo/.worktrees/review";
	useStore.setState({ projects, agents: [] });
	const direct = order === "New" ? feed() : feed(row);
	const key = agentKey("local", "agent-a");
	const current = () => readWorkConversationList(direct.getState().rows).rows;
	const backend = { id: "dure-local", generation: "local-v1" };
	const inspect = vi.fn().mockResolvedValue({
		state: "stable", backend, providerId: "antigravity", interactionProfile: "structured_protocol",
		interactionSessionId: "interaction-a", launchSelection: { permissionMode: "auto_edit" },
		executionProfile: { kind: "credential_reference", reference_id: "account", credential_generation: "1" },
		routeAuthority: { profileId: "local", target: { source: "local", hostId: "local" }, backend },
		projectionContext: {
			agent: { agentId: "agent-a" },
			project: { projectId: owned ? "agent-a" : "project", rootPath: owned ? path : "/repo" },
			workspace: { workspaceId: "workspace", rootPath: path },
		},
	});
	const readAgentRun = vi.fn().mockResolvedValue({ operationId: "start-a" });
	const readRunLaunch = vi.fn().mockResolvedValue({
		agentName: "Review", interactionProfile: "structured_protocol",
		worktree: owned ? { kind: "project_root" } : { kind: "dedicated", branch: "review", directoryName: "review", rootPath: path },
	});
	stop = installWorkAgentListing(direct, (id, scope) =>
		listUnlistedAgent(id, scope, { inspect, readAgentRun, readRunLaunch }),
	);
	if (order === "New") {
		useWorkNewStore.getState().setStarted(owned ? { ...started, place: path } : started);
		expect(inspect).toHaveBeenCalledOnce();
		direct.change({ rows: [row] });
	}
	expect(current()[0].key).toBe(key);
	expect(current()[0].agent).toBeUndefined();
	await vi.waitFor(() => expect(current()[0].agent?.app).toMatchObject({
		provider: "antigravity", projectId: owned ? "agent-a" : project.id, worktreePath: path,
		interactionProfile: { interactionSessionId: "interaction-a" },
	}));
	direct.change({ rows: [{ ...row, newest: { ...row.newest, seq: 2, author: "agent" } }] });
	expect(current()).toHaveLength(1);
	expect(current()[0]).toMatchObject({ key, direct: { conversation: "dm-a" } });
	expect(useStore.getState().spaces).toBe(initial.spaces);
	expect(useStore.getState().projects).toBe(projects);
	expect(inspect).toHaveBeenCalledOnce();
	expect(readRunLaunch).toHaveBeenCalledOnce();
});

it("adds the folder New started in, also when the feed listed its agent first (#3622)", async () => {
	const direct = feed(row);
	const placeOnly = agentFixture({ id: "agent-a", projectId: "agent-a" });
	const list = vi.fn<typeof listUnlistedAgent>(async (id, scope) => {
		if (id !== "agent-a") return false;
		const added = scope?.work?.startedHere?.("/repo") === true;
		useStore.setState({ agents: [{ ...placeOnly, ...(added ? { projectId: project.id } : {}) }] });
		return true;
	});
	stop = installWorkAgentListing(direct, list);
	await vi.waitFor(() => expect(useStore.getState().agents[0]?.projectId).toBe("agent-a"));
	// New's answer may come before the first read has settled.
	useWorkNewStore.getState().setStarted(started);
	await vi.waitFor(() => expect(useStore.getState().agents[0]?.projectId).toBe(project.id));
	direct.change({ rows: [{ ...row, newest: { ...row.newest, seq: 2 } }] });
	// Another agent's start says nothing about this one.
	useWorkNewStore.getState().setStarted({ ...started, agentId: "agent-b", conversation: "dm-b" });
	expect(list.mock.calls.filter(([id]) => id === "agent-a")).toHaveLength(2);
});

it("reads an agent in a folder of its own once more at most for New's answer", async () => {
	const direct = feed(row);
	const list = vi.fn<typeof listUnlistedAgent>(async () => {
		useStore.setState({ agents: [agentFixture({ id: "agent-a", projectId: "agent-a" })] });
		return true;
	});
	stop = installWorkAgentListing(direct, list);
	await vi.waitFor(() => expect(useStore.getState().agents).toHaveLength(1));
	useWorkNewStore.getState().setStarted({ ...started, place: "/owned/review" });
	await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(2));
	await list.mock.results[1].value;
	await Promise.resolve();
	for (const seq of [2, 3]) direct.change({ rows: [{ ...row, newest: { ...row.newest, seq } }] });
	expect(list).toHaveBeenCalledTimes(2);
});

it("does not revive a removed row from the last start or publish a late result", async () => {
	const direct = feed();
	const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
	stop = installWorkAgentListing(direct, list);
	useWorkNewStore.getState().setStarted(started);
	const work = list.mock.calls[0][1]?.work;
	expect(work?.startedHere?.("/repo")).toBe(true);
	expect(work?.startedHere?.("/another")).toBe(false);
	useWorkNewStore.getState().setStarted({ ...started, place: "C:/work/app" });
	expect(work?.startedHere?.("C:\\work\\app")).toBe(true);
	useWorkNewStore.getState().setStarted(started);
	direct.change({ rows: [row] });
	expect(work?.current()).toBe(true);
	direct.change({ rows: [] });
	expect(work?.current()).toBe(false);
	await Promise.resolve();
	direct.change({});
	expect(list).toHaveBeenCalledOnce();
});

it("retries a failed lookup on selection, never on an unrelated feed change", async () => {
	const direct = feed(row);
	const list = vi.fn<typeof listUnlistedAgent>().mockRejectedValue(new Error("offline"));
	stop = installWorkAgentListing(direct, list);
	await Promise.resolve();
	direct.change({ unread: 1 });
	expect(list).toHaveBeenCalledOnce();
	useWorkConversationStore.setState({ selected: agentKey("local", "agent-a") });
	await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(2));
	stop();
	expect(list.mock.calls[1][1]?.work?.current()).toBe(false);
});

it("skips unreachable, departed, ambiguous and already owned agents", () => {
	const direct = feed(row);
	direct.change({ sources: [{ profile: "local", state: "unreachable", notSent: [] }] });
	const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(true);
	stop = installWorkAgentListing(direct, list);
	const party = row.with[1];
	direct.change({ sources: [{ profile: "local", state: "ready", notSent: [] }], rows: [
		{ ...row, with: [{ ...party, here: false }] },
		{ ...row, with: [party, { ...party, agentId: "agent-b" }] },
	] });
	useStore.setState({ agents: [agentFixture({ id: "agent-a" })] });
	direct.change({ rows: [row] });
	expect(list).not.toHaveBeenCalled();
});

it("uses the server from New when the feed already has the conversation and the first inspection was busy", async () => {
	const direct = feed();
	const list = vi.fn<typeof listUnlistedAgent>().mockRejectedValueOnce(new Error("inspection busy")).mockResolvedValue(false);
	stop = installWorkAgentListing(direct, list);
	direct.change({
		rows: [{ ...row, source: { profile: "server" } }],
		sources: [{ profile: "server", state: "ready", notSent: [] }],
	});
	useWorkNewStore.getState().setStarted({ ...started, profile: "server" });
	await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(2));
	expect(list.mock.calls.map(([id, scope]) => [id, scope?.work?.profile])).toEqual([
		["agent-a","server"],
		["agent-a","server"],
	]);
});

it("attaches a stopped terminal worker DM into its project as exited without adding spaces or projects", async () => {
	const lead = agentFixture({ id: "agent-lead", name: "lead", projectId: project.id });
	const projects = [project];
	useStore.setState({ projects, agents: [lead], agentActivity: {}, stats: { ...initial.stats, agentsStarted: 0 } });
	const direct = feed(row);
	const key = agentKey("local", "agent-a");
	const current = () => readWorkConversationList(direct.getState().rows).rows;
	const backend = { id: "dure-local", generation: "local-v1" };
	const worktreePath = "/repo/.worktrees/worker-a";
	const generation = {
		runnerPrincipal: "runner",
		runnerInstance: "instance",
		channelEpoch: "1",
		hostInstanceId: "host",
		terminalEpoch: "terminal",
	};
	const inspect = vi.fn().mockResolvedValue({
		state: "closed",
		agentId: "agent-a",
		operationId: "close-a",
		stage: "stopped",
		closedBy: "runtime_stop",
		providerConversationRef: "conversation-worker-a",
		source: {
			selectionRevision: 2,
			interactionProfile: "native_cli",
			launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
			executionProfile: { kind: "provider_default" },
		},
		backend,
		backendProfileId: "local",
		routeAuthority: { profileId: "local", target: { source: "local", hostId: "local" }, backend },
		projectionContext: {
			schemaVersion: 1,
			identity: { kind: "registered" },
			agent: { agentId: "agent-a", workspaceId: "workspace-a", providerId: "claude" },
			project: { projectId: "project-1", rootPath: "/repo" },
			workspace: { workspaceId: "workspace-a", projectId: "project-1", rootPath: worktreePath },
		},
	});
	const readAgentRun = vi.fn().mockResolvedValue({ operationId: "spawn-a" });
	const readRunLaunch = vi.fn().mockResolvedValue({
		interactionProfile: "native_cli",
		operationId: "spawn-a",
		workspaceId: "workspace-a",
		providerId: "claude",
		agentId: "agent-a",
		agentName: "worker-a",
		projectId: "project-1",
		parent: { agentId: "agent-lead" },
		startedAtMs: 1_797_000_000_000,
		worktree: { kind: "dedicated", branch: "agent/worker-a", directoryName: "worker-a", rootPath: worktreePath },
		preparedSessionId: "session-a",
		sessionId: "session-a",
		launchIdempotencyKey: "spawn-runtime:spawn-a",
		generation,
	});
	stop = installWorkAgentListing(direct, (id, scope) =>
		listUnlistedAgent(id, scope, { inspect, readAgentRun, readRunLaunch }),
	);
	await vi.waitFor(() =>
		expect(current().find((entry) => entry.key === key)?.agent).toMatchObject({
			lead: agentKey("local", "agent-lead"),
			app: {
				id: "agent-a",
				name: "worker-a",
				provider: "claude",
				projectId: project.id,
				worktreePath,
				branch: "agent/worker-a",
				conversationId: "conversation-worker-a",
				runParent: { agentId: "agent-lead" },
			},
		}),
	);
	expect(useStore.getState().agentActivity["agent-a"]).toBe("exited");
	expect(useStore.getState().stats.agentsStarted).toBe(0);
	expect(useStore.getState().spaces).toBe(initial.spaces);
	expect(useStore.getState().projects).toBe(projects);
});

it("attaches a live-in-control-plane terminal worker DM as exited when its Hmux session is absent", async () => {
	const projects = [project];
	useStore.setState({ projects, agents: [], agentActivity: {}, stats: { ...initial.stats, agentsStarted: 0 } });
	const direct = feed(row);
	const key = agentKey("local", "agent-a");
	const current = () => readWorkConversationList(direct.getState().rows).rows;
	const backend = { id: "dure-local", generation: "local-v1" };
	const worktreePath = "/repo/.worktrees/worker-a";
	const generation = {
		runnerPrincipal: "runner",
		runnerInstance: "instance",
		channelEpoch: "1",
		hostInstanceId: "host",
		terminalEpoch: "terminal",
	};
	const inspect = vi.fn().mockResolvedValue({
		state: "stable",
		agentId: "agent-a",
		providerId: "claude",
		interactionProfile: "native_cli",
		executionProfile: { kind: "provider_default" },
		providerConversationRef: null,
		launchSelection: { model: null, effort: null, permissionMode: "default" },
		sessionId: "session-a",
		workspaceId: "workspace-a",
		launchIdempotencyKey: "spawn-runtime:spawn-a",
		stopFence: generation,
		backend,
		backendProfileId: "local",
		routeAuthority: { profileId: "local", target: { source: "local", hostId: "local" }, backend },
		projectionContext: {
			schemaVersion: 1,
			identity: { kind: "registered" },
			agent: { agentId: "agent-a", workspaceId: "workspace-a", providerId: "claude" },
			project: { projectId: "project-1", rootPath: "/repo" },
			workspace: { workspaceId: "workspace-a", projectId: "project-1", rootPath: worktreePath },
		},
	});
	const readAgentRun = vi.fn().mockResolvedValue({ operationId: "spawn-a" });
	const readRunLaunch = vi.fn().mockResolvedValue({
		interactionProfile: "native_cli",
		operationId: "spawn-a",
		workspaceId: "workspace-a",
		providerId: "claude",
		agentId: "agent-a",
		agentName: "worker-a",
		projectId: "project-1",
		worktree: { kind: "dedicated", branch: "agent/worker-a", directoryName: "worker-a", rootPath: worktreePath },
		preparedSessionId: "session-a",
		sessionId: "session-a",
		launchIdempotencyKey: "spawn-runtime:spawn-a",
		generation,
	});
	const presentTerminal = vi.fn().mockRejectedValue(
		Object.assign(new Error("managed Run session was not found"), { code: "managed_session_not_found" }),
	);
	stop = installWorkAgentListing(direct, (id, scope) =>
		listUnlistedAgent(id, scope, { inspect, readAgentRun, readRunLaunch, presentTerminal }),
	);
	await vi.waitFor(() =>
		expect(current().find((entry) => entry.key === key)?.agent?.app).toMatchObject({
			id: "agent-a",
			name: "worker-a",
			provider: "claude",
			projectId: project.id,
			worktreePath,
			branch: "agent/worker-a",
		}),
	);
	expect(useStore.getState().agentActivity["agent-a"]).toBe("exited");
	expect(useStore.getState().stats.agentsStarted).toBe(0);
});

describe("an agent with nothing to list (#3532)", () => {
	const key = agentKey("local", "agent-a");
	const failure = { agentId: "agent-a", name: "review", operationId: "start-a" } as FailedStart;
	const shown = () => useFailedStarts.getState().starts.get(key);
	const reads = (...answers: Awaited<ReturnType<typeof readStart>>[]) => {
		const read = vi.fn<typeof readStart>();
		for (const answer of answers) read.mockResolvedValueOnce(answer);
		return read.mockResolvedValue({ is: "other" });
	};

	it("keeps its failed start until it is listed or its conversation goes", async () => {
		const direct = feed(row);
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "failed", updatedAtMs: 1, start: failure }, { is: "failed", updatedAtMs: 1, start: failure });
		stop = installWorkAgentListing(direct, list, read);
		await vi.waitFor(() => expect(shown()).toBe(failure));
		list.mockResolvedValue(true);
		useWorkConversationStore.setState({ selected: key });
		await vi.waitFor(() => expect(shown()).toBeUndefined());
		expect(read).toHaveBeenCalledOnce();
		list.mockResolvedValue(false);
		direct.change({ rows: [{ ...row, newest: { ...row.newest, seq: 2 } }] });
		await vi.waitFor(() => expect(shown()).toBe(failure));
		direct.change({ rows: [] });
		expect(shown()).toBeUndefined();
	});

	it("reads one that is still starting again until it settles", async () => {
		vi.useFakeTimers();
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "starting" }, { is: "failed", updatedAtMs: 1, start: failure });
		stop = installWorkAgentListing(feed(row), list, read);
		await vi.advanceTimersByTimeAsync(29_000);
		expect(read).toHaveBeenCalledOnce();
		expect(shown()).toBeUndefined();
		await vi.advanceTimersByTimeAsync(2_000);
		expect(shown()).toBe(failure);
		await vi.advanceTimersByTimeAsync(300_000);
		expect(read).toHaveBeenCalledTimes(2);
	});

	it("says one waits about its folder, and reads it again as soon as the questions change (#3460)", async () => {
		const waits = () => useFailedStarts.getState().waits.get(key);
		const waiting = { is: "waits", updatedAtMs: 1, name: "review" } as const;
		const direct = feed(row);
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "starting" }, waiting, { is: "starting" }, waiting);
		stop = installWorkAgentListing(direct, list, read);
		await vi.waitFor(() => expect(read).toHaveBeenCalledOnce());
		const named = { agentId: "agent-a", name: "review" };
		for (const [reading, kept] of [[2, named], [3, undefined], [4, named]] as const) {
			// Once is enough, also while the read before it is still at it.
			useFailedStarts.getState().questionsChanged();
			await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(reading));
			await vi.waitFor(() => expect(waits()).toEqual(kept));
		}
		expect(shown()).toBeUndefined();
		direct.change({ rows: [] });
		expect(waits()).toBeUndefined();
	});

	const gone = { ...row, with: row.with.map((each) => (each.agentId ? { ...each, here: false } : each)) };
	const declined: FailedStart = { ...failure, onlyRemove: true, folderDeclined: true };

	it("says why once the person didn't trust its folder, though its backend has it no more (#3460)", async () => {
		const direct = feed(row);
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "waits", updatedAtMs: 1, name: "review" }).mockResolvedValue({ is: "failed", updatedAtMs: 1, start: declined });
		stop = installWorkAgentListing(direct, list, read);
		await vi.waitFor(() => expect(useFailedStarts.getState().waits.has(key)).toBe(true));
		direct.change({ rows: [gone] });
		useFailedStarts.getState().questionsChanged();
		await vi.waitFor(() => expect(shown()).toBe(declined));
		const readings = read.mock.calls.length;
		direct.change({ rows: [{ ...gone }] });
		expect(shown()).toBe(declined);
		expect(read).toHaveBeenCalledTimes(readings);
	});

	it("no longer says one waits once its backend has it no more and can't be read", async () => {
		vi.useFakeTimers();
		const direct = feed(row);
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "waits", updatedAtMs: 1, name: "review" }).mockRejectedValue(new Error("away"));
		stop = installWorkAgentListing(direct, list, read);
		await vi.advanceTimersByTimeAsync(0);
		direct.change({ rows: [gone] });
		await vi.advanceTimersByTimeAsync(31_000);
		expect(useFailedStarts.getState().waits.has(key)).toBe(true);
		await vi.advanceTimersByTimeAsync(600_000);
		expect(useFailedStarts.getState().waits.has(key)).toBe(false);
		expect(read).toHaveBeenCalledTimes(6);
	});

	it("drops a failed start that was removed elsewhere, also while it is selected", async () => {
		const direct = feed(row);
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "failed", updatedAtMs: 1, start: failure }).mockResolvedValue({ is: "failed", updatedAtMs: 1, start: { ...failure, onlyRemove: true } });
		useWorkConversationStore.setState({ selected: key });
		stop = installWorkAgentListing(direct, list, read);
		await vi.waitFor(() => expect(shown()).toBe(failure));
		direct.change({ rows: [gone] });
		await vi.waitFor(() => expect(shown()).toBeUndefined());
	});

	it("reads an agent its backend has no more only when it is selected, and says only that (#3460)", async () => {
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "failed", updatedAtMs: 1, start: { ...failure, onlyRemove: true } }, { is: "failed", updatedAtMs: 1, start: declined });
		stop = installWorkAgentListing(feed(gone), list, read);
		expect(read).not.toHaveBeenCalled();
		useWorkConversationStore.setState({ selected: key });
		await vi.waitFor(() => expect(read).toHaveBeenCalledOnce());
		await Promise.resolve();
		expect(shown()).toBeUndefined();
		useWorkConversationStore.setState({ selected: null });
		useWorkConversationStore.setState({ selected: key });
		await vi.waitFor(() => expect(shown()).toBe(declined));
	});

	it("reads it again once the person's try or removal answered, even with an error", async () => {
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const ended: FailedStart = { ...failure, onlyRemove: true };
		const read = reads({ is: "failed", updatedAtMs: 1, start: failure }, { is: "failed", updatedAtMs: 1, start: ended });
		stop = installWorkAgentListing(feed(row), list, read);
		await vi.waitFor(() => expect(shown()).toBe(failure));
		// Its backend is not there, so the removal can't say how it went.
		expect(await useFailedStarts.getState().remove(key)).toBe(false);
		await vi.waitFor(() => expect(shown()).toBe(ended));
		await useFailedStarts.getState().retry(key, "local");
		await vi.waitFor(() => expect(shown()).toBeUndefined());
		expect(read).toHaveBeenCalledTimes(3);
	});

	it("reads again after a read that failed, and stops after five in a row", async () => {
		vi.useFakeTimers();
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		const read = reads({ is: "failed", updatedAtMs: 1, start: failure }).mockRejectedValue(new Error("away"));
		stop = installWorkAgentListing(feed(row), list, read);
		await vi.advanceTimersByTimeAsync(0);
		expect(shown()).toBe(failure);
		useFailedStarts.setState({ again: { key } });
		await vi.advanceTimersByTimeAsync(31_000);
		expect(read).toHaveBeenCalledTimes(3);
		expect(shown()).toBe(failure);
		await vi.advanceTimersByTimeAsync(600_000);
		expect(read).toHaveBeenCalledTimes(6);
		list.mockResolvedValue(true);
		useWorkConversationStore.setState({ selected: key });
		await vi.advanceTimersByTimeAsync(0);
		expect(shown()).toBeUndefined();
	});

	it("keeps it while its backend is away", async () => {
		const direct = feed(row);
		const list = vi.fn<typeof listUnlistedAgent>().mockResolvedValue(false);
		stop = installWorkAgentListing(direct, list, reads({ is: "failed", updatedAtMs: 1, start: failure }));
		await vi.waitFor(() => expect(shown()).toBe(failure));
		direct.change({ sources: [] });
		expect(shown()).toBe(failure);
		direct.change({ rows: [] });
		expect(shown()).toBeUndefined();
	});
});
