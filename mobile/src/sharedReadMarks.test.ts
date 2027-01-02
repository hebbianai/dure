import { describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() =>
	vi.fn(
		async (
			_command?: string,
			_args?: { input?: { readThrough?: number } },
		): Promise<{
			applied: boolean;
			readThrough: number | null;
			code: string | null;
		}> => ({ applied: true, readThrough: 3, code: null }),
	),
);
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import type { CensusModel } from "./censusView";
import { homeRows, markedAgentId, readMarkKey } from "./homeProjection";
import type { HubProbeSession } from "./ipc";
import { SHOWN_SETTLE_MS } from "./seenResults";
import {
	createReadMarkWriter,
	createSharedSeenResults,
	readMarkTarget,
	readMarkTargetOf,
} from "./sharedReadMarks";

const now = 1_700_000_000_000;

function session(
	id: string,
	patch: Partial<HubProbeSession> = {},
	read?: { terminalEpoch: string; turns: number; readThrough?: number },
): HubProbeSession {
	return {
		session_id: id,
		session_name: `Agent ${id}`,
		workspace_id: "qa",
		session_class: "managed",
		lifecycle: "ready",
		provider_id: "codex",
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: `epoch-${id}`,
		capabilities: [],
		ready: true,
		box_id: "this-laptop",
		box_label: "QA Mac",
		conversation: true,
		mark_read: true,
		...patch,
		presentation: {
			displayState: "waiting",
			activityAt: now - 60_000,
			kind: "agent",
			agentId: `agent-${id}`,
			...(read ? { read } : {}),
			...patch.presentation,
		},
	};
}

function rows(sessions: HubProbeSession[]) {
	const model: Pick<CensusModel, "census" | "hubs" | "layout" | "held"> = {
		census: [],
		hubs: [{ hubId: "qa-hub", hubLabel: "QA Mac", reachable: true, sessions }],
		layout: { desktop_order: [], placements: {} },
	};
	return homeRows(model as CensusModel).rows;
}

const key = (id: string) => JSON.stringify(["qa-hub", "this-laptop", "qa", id]);

describe("readMarkTarget", () => {
	it("reads the agent through its newest finished turn, in the count its computer names", () => {
		const [view] = rows([session("a", {}, { terminalEpoch: "terminal-1", turns: 3, readThrough: 2 })]);
		expect(readMarkTarget(view)).toEqual({
			hubId: "qa-hub",
			agentId: "agent-a",
			terminalEpoch: "terminal-1",
			readThrough: 3,
		});
		// A new Host's starting result is read through turn 0.
		const [fresh] = rows([session("b", {}, { terminalEpoch: "terminal-2", turns: 0 })]);
		expect(readMarkTarget(fresh)?.readThrough).toBe(0);
	});

	it("asks nothing of a computer that takes no mark, names no count, or already reads that far", () => {
		const read = { terminalEpoch: "terminal-1", turns: 3 };
		for (const view of rows([
			session("older", { mark_read: undefined }, read),
			session("uncounted", {}),
			session("read", {}, { ...read, readThrough: 3 }),
			session("nobody", { presentation: { agentId: undefined } }, read),
		])) {
			expect(readMarkTarget(view), view.row.sessionId).toBeUndefined();
		}
		const offline = homeRows({
			census: [],
			hubs: [
				{ hubId: "offline-hub", hubLabel: "Offline", reachable: false, sessions: [session("cross", { ready: false })] },
				{ hubId: "live-hub", hubLabel: "Live", reachable: true, sessions: [session("cross", { ready: false }, read)] },
			],
			layout: { desktop_order: [], placements: {} },
		} as unknown as CensusModel).rows;
		expect(markedAgentId(offline[0])).toBe("agent-cross");
		expect(offline[0].read).toEqual(read);
		expect(readMarkTarget(offline[0])).toBeUndefined();
	});

	it("finds the row a seen card key names", () => {
		const listed = rows([
			session("a", {}, { terminalEpoch: "terminal-1", turns: 1 }),
			session("b", {}, { terminalEpoch: "terminal-1", turns: 2 }),
		]);
		expect(readMarkTargetOf(listed, key("b"))?.agentId).toBe("agent-b");
		expect(readMarkTargetOf(listed, key("gone"))).toBeUndefined();
	});
});

describe("createReadMarkWriter", () => {
	const target = { hubId: "qa-hub", agentId: "agent-a", terminalEpoch: "t", readThrough: 2 };
	const flush = async () => {
		for (let i = 0; i < 4; i += 1) await Promise.resolve();
	};

	it("sends a mark once, and again only past what the computer holds", async () => {
		let settle: (outcome: { applied: boolean; readThrough: number | null; code: null }) => void =
			() => undefined;
		const send = vi.fn(
			() =>
				new Promise<{ applied: boolean; readThrough: number | null; code: null }>(
					(resolve) => (settle = resolve),
				),
		);
		const { write } = createReadMarkWriter(send);
		write(target);
		write(target);
		write(undefined);
		expect(send).toHaveBeenCalledTimes(1);
		// The computer holds more than asked: another window read further.
		settle({ applied: true, readThrough: 3, code: null });
		await flush();
		write(target);
		write({ ...target, readThrough: 3 });
		expect(send).toHaveBeenCalledTimes(1);
		write({ ...target, readThrough: 4 });
		expect(send).toHaveBeenCalledTimes(2);
	});

	it("takes a mark held to the turns finished as sent", async () => {
		const send = vi.fn().mockResolvedValue({ applied: true, readThrough: 1, code: null });
		const { write } = createReadMarkWriter(send);
		write(target);
		await flush();
		write(target);
		expect(send).toHaveBeenCalledTimes(1);
		// A turn past the one asked is sent again.
		write({ ...target, readThrough: 3 });
		expect(send).toHaveBeenCalledTimes(2);
	});

	it("keeps every mark it sent, as far as it or the computer's answer reads", async () => {
		const send = vi
			.fn()
			.mockResolvedValueOnce({ applied: true, readThrough: 5, code: null })
			.mockRejectedValueOnce(new Error("offline"));
		const { write, sent } = createReadMarkWriter(send);
		const count = readMarkKey(target.hubId, target.agentId, target.terminalEpoch);
		write(target);
		expect(sent().get(count)).toBe(2);
		await flush();
		expect(sent().get(count)).toBe(5);
		// Unsent for now, it still counts here: the person read it.
		write({ ...target, terminalEpoch: "u", readThrough: 1 });
		await flush();
		expect(sent().get(readMarkKey(target.hubId, target.agentId, "u"))).toBe(1);
	});

	it("sends again after a failure, and never for an agent the computer keeps no mark of", async () => {
		const send = vi
			.fn()
			.mockRejectedValueOnce(new Error("offline"))
			.mockResolvedValueOnce({ applied: false, readThrough: null, code: "agent_unknown" });
		const { write } = createReadMarkWriter(send);
		write(target);
		await flush();
		write(target);
		await flush();
		write({ ...target, readThrough: 5 });
		write({ ...target, terminalEpoch: "u" });
		expect(send).toHaveBeenCalledTimes(2);
	});
});

describe("createSharedSeenResults", () => {
	it("never raises read marks while the document is hidden (#5689)", () => {
		invoke.mockClear();
		localStorage.clear();
		const listed = rows([session("a", {}, { terminalEpoch: "terminal-1", turns: 3, readThrough: 1 })]);
		localStorage.setItem("dure.homeSeenResults.v1", JSON.stringify([[key("a"), Date.now()]]));
		let visibility: DocumentVisibilityState = "hidden";
		const visibilitySpy = vi
			.spyOn(document, "visibilityState", "get")
			.mockImplementation(() => visibility);
		const shared = createSharedSeenResults(() => listed);
		try {
			shared.readMarks();
			expect(invoke).not.toHaveBeenCalled();

			visibility = "visible";
			shared.readMarks();
			expect(invoke).toHaveBeenCalledTimes(1);
			expect(invoke).toHaveBeenCalledWith("hub_mark_agent_read", {
				id: "qa-hub",
				input: { agentId: "agent-a", terminalEpoch: "terminal-1", readThrough: 3 },
			});
		} finally {
			shared.dispose();
			localStorage.clear();
			visibilitySpy.mockRestore();
		}
	});

	it("sends the read mark when the settle window finishes before the phone locks, and marks nothing when hidden inside it (#5689)", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(now);
		localStorage.clear();
		let visibility: DocumentVisibilityState = "visible";
		const visibilitySpy = vi
			.spyOn(document, "visibilityState", "get")
			.mockImplementation(() => visibility);
		const setVisibility = (next: DocumentVisibilityState) => {
			visibility = next;
			document.dispatchEvent(new Event("visibilitychange"));
		};
		const calledWhile: DocumentVisibilityState[] = [];
		invoke.mockReset();
		invoke.mockImplementation(async (_command, args) => {
			calledWhile.push(document.visibilityState);
			if (document.visibilityState === "hidden") {
				return { applied: false, readThrough: null, code: "unavailable" };
			}
			return {
				applied: true,
				readThrough: args?.input?.readThrough ?? null,
				code: null,
			};
		});

		const agentScreen = {
			kind: "agent-chat",
			source: { kind: "hub", id: "qa-hub", boxId: "this-laptop" },
			session: { session_id: "a", workspace_id: "qa" },
		};
		let currentRows = rows([
			session("a", { presentation: { activityAt: now - 60_000 } }, { terminalEpoch: "terminal-1", turns: 1, readThrough: 1 }),
		]);
		const shared = createSharedSeenResults(() => currentRows);
		try {
			shared.look(agentScreen);
			setVisibility("hidden");

			// A new turn finishes while locked; the person unlocks back onto the same chat.
			vi.advanceTimersByTime(30_000);
			setVisibility("visible");

			// The catalog lands inside SHOWN_SETTLE_MS, and no further catalog arrives.
			vi.advanceTimersByTime(500);
			currentRows = rows([
				session(
					"a",
					{ presentation: { activityAt: now + 10_000 } },
					{ terminalEpoch: "terminal-1", turns: 2, readThrough: 1 },
				),
			]);
			shared.readMarks();
			shared.look(agentScreen);
			expect(invoke).not.toHaveBeenCalled();

			// When SHOWN_SETTLE_MS finishes, the mark goes out while the app is still visible.
			await vi.advanceTimersByTimeAsync(SHOWN_SETTLE_MS - 500);
			expect(invoke).toHaveBeenCalledTimes(1);
			expect(invoke).toHaveBeenCalledWith("hub_mark_agent_read", {
				id: "qa-hub",
				input: { agentId: "agent-a", terminalEpoch: "terminal-1", readThrough: 2 },
			});
			expect(calledWhile).toEqual(["visible"]);

			// Locking a couple of seconds later does not need a hidden mark.
			vi.advanceTimersByTime(2_000);
			setVisibility("hidden");
			expect(invoke).toHaveBeenCalledTimes(1);

			// Locking inside SHOWN_SETTLE_MS still marks nothing.
			const turnThreeAt = Date.now() + 10_000;
			vi.advanceTimersByTime(30_000);
			setVisibility("visible");
			vi.advanceTimersByTime(500);
			currentRows = rows([
				session(
					"a",
					{ presentation: { activityAt: turnThreeAt } },
					{ terminalEpoch: "terminal-1", turns: 3, readThrough: 2 },
				),
			]);
			shared.readMarks();
			shared.look(agentScreen);
			vi.advanceTimersByTime(500);
			setVisibility("hidden");
			await vi.advanceTimersByTimeAsync(SHOWN_SETTLE_MS * 2);
			expect(invoke).toHaveBeenCalledTimes(1);
		} finally {
			shared.dispose();
			localStorage.clear();
			visibilitySpy.mockRestore();
			invoke.mockReset();
			invoke.mockResolvedValue({ applied: true, readThrough: 3, code: null });
			vi.useRealTimers();
		}
	});
});
