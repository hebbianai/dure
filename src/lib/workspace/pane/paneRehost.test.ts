import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentUpdateRowState } from "@/lib/agents/agentUpdate";
import {
	getAgentUpdateRun,
	heldAgentUpdateRow,
	resetAgentUpdateRunForTest,
} from "@/lib/agents/agentUpdateRun";
import { paneActionPending } from "@/lib/workspace/pane/paneActionRegistry";
import { t } from "@/lib/i18n";
import {
	PaneAgentUpdateError,
	rehostPaneOnCurrentBuild,
	runPaneRehost,
	updatePaneAgent,
} from "./paneRehost";

const mocks = vi.hoisted(() => ({
	rehost: vi.fn(),
	update: vi.fn(),
	host: {
		revision: "1",
		resting: { kind: "waiting", reason: "agent_working", message: "" },
	} as { revision: string; resting: AgentUpdateRowState },
	hostReport: undefined as (() => void) | undefined,
}));
vi.mock("@/lib/sessions/managed/managedBuildRehostWorkflow", () => ({
	rehostManagedBuild: mocks.rehost,
}));
vi.mock("@/lib/agents/agentUpdateBackend", () => ({
	agentUpdateBackend: {
		update: mocks.update,
		check: vi.fn(),
		startAgain: vi.fn(),
		host: () => mocks.host,
		focused: () => new Set(),
		watchHosts: (wake: () => void) => {
			mocks.hostReport = wake;
			return () => {
				mocks.hostReport = undefined;
			};
		},
		tick: () => () => {},
		now: () => 0,
	},
}));

const candidate = {
	agentId: "agent-1",
	sessionId: "session-1",
	name: "agent-1",
	fromVersion: "0.2.142",
	toVersion: "0.2.151",
};

afterEach(() => {
	vi.clearAllMocks();
	// A test that stopped early leaves its queued answers behind.
	mocks.update.mockReset();
	resetAgentUpdateRunForTest();
	mocks.host = {
		revision: "1",
		resting: { kind: "waiting", reason: "agent_working", message: "" },
	};
});

function deferred() {
	let resolve!: () => void;
	let reject!: (error: unknown) => void;
	const promise = new Promise<void>((done, fail) => {
		resolve = done;
		reject = fail;
	});
	return { promise, resolve, reject };
}

describe("rehosting the runtime a pane presents", () => {
	it("shows the pane in progress until the replacement settles", async () => {
		const replacement = deferred();
		const running = runPaneRehost("pane-1", () => replacement.promise);
		expect(paneActionPending("pane-1", "rehost")).toBe(true);
		replacement.resolve();
		await running;
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("runs one replacement per pane, whichever control asked", async () => {
		const replacement = deferred();
		const first = runPaneRehost("pane-1", () => replacement.promise);
		const second = vi.fn(async () => {});
		await expect(runPaneRehost("pane-1", second)).rejects.toThrow(
			"already running",
		);
		expect(second).not.toHaveBeenCalled();
		// Another pane is not held up.
		await runPaneRehost("pane-2", async () => {});
		replacement.reject(new Error("rehost failed"));
		await expect(first).rejects.toThrow("rehost failed");
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("rehosts an Agent on the current build through its pane", async () => {
		mocks.rehost.mockImplementationOnce(async () => {
			expect(paneActionPending("pane-1", "rehost")).toBe(true);
		});
		await rehostPaneOnCurrentBuild("agent-1", "pane-1");
		expect(mocks.rehost).toHaveBeenCalledExactlyOnceWith("agent-1", "pane-1");
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("updates a local Agent through Update agents' restart, in progress on its pane", async () => {
		mocks.update.mockImplementationOnce(async () => {
			expect(paneActionPending("pane-1", "rehost")).toBe(true);
			return { kind: "updated" };
		});
		await updatePaneAgent(candidate, "pane-1");
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith(candidate);
		expect(mocks.rehost).not.toHaveBeenCalled();
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("says why an update did not happen, with the state it found", async () => {
		mocks.update.mockResolvedValueOnce({
			kind: "waiting",
			reason: "agent_working",
			message: "",
		});
		const waited = await updatePaneAgent(candidate, "pane-1").catch(
			(error: unknown) => error,
		);
		expect(waited).toBeInstanceOf(PaneAgentUpdateError);
		expect((waited as PaneAgentUpdateError).state.kind).toBe("waiting");
		expect((waited as PaneAgentUpdateError).message).toBe(
			`${t("agents.update.state.working")}. ${t("agents.update.refreshNow")}`,
		);
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("hands an agent refused for now to Update agents, which updates it once it rests, with no second click", async () => {
		mocks.update
			.mockResolvedValueOnce({ kind: "waiting", reason: "agent_working", message: "" })
			.mockResolvedValueOnce({ kind: "updated" });
		await expect(updatePaneAgent(candidate, "pane-1")).rejects.toBeInstanceOf(
			PaneAgentUpdateError,
		);
		expect(mocks.update).toHaveBeenCalledOnce();
		expect(heldAgentUpdateRow("agent-1")?.state.kind).toBe("waiting");

		// Its Host reports it at rest: the run asks again by itself.
		mocks.host = { revision: "2", resting: { kind: "ready", scheduled: false } };
		mocks.hostReport?.();
		await vi.waitFor(() =>
			expect(getAgentUpdateRun().rows).toEqual([
				{ ...candidate, state: { kind: "updated" } },
			]),
		);
		expect(mocks.update).toHaveBeenCalledTimes(2);
		expect(mocks.update).toHaveBeenLastCalledWith(
			expect.objectContaining({ agentId: "agent-1" }),
		);
	});

	it("reads a request that failed before the restart as refused: the agent runs on", async () => {
		mocks.update.mockRejectedValueOnce(new Error("backend unreachable"));
		const refused = await updatePaneAgent(candidate, "pane-1").catch(
			(error: unknown) => error,
		);
		expect((refused as PaneAgentUpdateError).state).toEqual({
			kind: "refused",
			message: "backend unreachable",
		});
		expect((refused as PaneAgentUpdateError).message).toBe(
			t("agents.update.state.refused", {
				message: "backend unreachable.",
				version: "0.2.142",
			}),
		);
	});
});
