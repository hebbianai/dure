import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { routesForRow } from "./allSessions";
import { recoveryText } from "./agentRowText";
import type { CensusModel } from "./censusView";
import { homeRowDisplayState, homeRows, sessionStop } from "./homeProjection";
import type { HubProbeSession } from "./ipc";
import { paintSessionState, renderSessionScreen } from "./sessionScreen";

const now = 1_700_000_000_000;
function session(
	id: string,
	activityAt: number,
	provider: "claude" | "codex",
	hostId?: string,
): HubProbeSession {
	return {
		session_id: id,
		session_name: id,
		workspace_id: "qa",
		session_class: "standalone",
		lifecycle: "ready",
		provider_id: provider,
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: "t",
		capabilities: [],
		ready: true,
		box_id: hostId ?? "this-laptop",
		box_label: hostId ?? "QA Mac",
		presentation: {
			activityAt,
			provider,
			kind: "agent",
			hostId,
			hostLabel: hostId ?? "QA Mac",
			projectId: id === "three" ? "p2" : "p1",
			projectName: id === "three" ? "Other" : "Dure",
			cwd: `/repo/${id}`,
			detail: `Detail ${id}`,
			displayState: id === "two" ? "blocked" : "working",
			// An older desktop still sends the Git marks the rows lost (#2906).
			...{ git: { worktree: 51, committed: 2, ahead: 0, behind: 6 } },
		},
	};
}
function fixture(): CensusModel {
	return {
		census: [],
		hubs: [
			{
				hubId: "qa",
				hubLabel: "QA Mac",
				reachable: true,
				sessions: [
					session("one", now - 180_000, "claude"),
					session("two", now - 60_000, "codex"),
					session("three", now - 3600_000, "codex", "remote"),
				],
			},
		],
		failures: [],
		busy: false,
		emptyMessage: "",
		layout: {
			placements: {
				one: {
					desktop: "Work",
					project: "Dure",
					order: 0,
					branch: "feature/one",
				},
				two: {
					desktop: "Personal",
					project: "Dure",
					order: 0,
					branch: "feature/two",
				},
				three: { desktop: "Personal", project: "Other", order: 1 },
			},
			desktop_order: ["Work", "Personal"],
		},
	};
}
let model: CensusModel;

beforeEach(() => {
	localStorage.clear();
	vi.useFakeTimers();
	vi.setSystemTime(now);
	model = fixture();
});
afterEach(() => {
	vi.useRealTimers();
	localStorage.clear();
	document.body.replaceChildren();
});

it("passes the quiet time only from a reachable computer reporting a working turn", () => {
	const hub = model.hubs[0];
	const quietSinceMs = now - 83 * 60_000;
	const sessions = hub.sessions.map(row => ({ ...row, presentation: { ...row.presentation, quietSinceMs } }));
	const rows = (reachable: boolean) => homeRows({ ...model, hubs: [{ ...hub, sessions, reachable }] }).rows;
	const live = rows(true);
	expect(live.find(view => view.row.sessionId === "one")?.quietSinceMs).toBe(quietSinceMs);
	expect(live.find(view => view.row.sessionId === "two")?.quietSinceMs).toBeUndefined();
	expect(rows(false).every(view => view.quietSinceMs === undefined)).toBe(true);
});

it("uses the hub presentation when the preferred attach route is direct SSH", () => {
	const original = model.hubs[0].sessions[2];
	model = {
		...model,
		census: [
			{
				serverId: "ssh",
				serverLabel: "Remote",
				reachable: true,
				session: { ...original, session_name: "slug" },
			},
		],
	};
	const row = homeRows(model).rows.find((value) => value.row.sessionId === "three");
	expect(row?.row.source.kind).toBe("ssh");
	expect(row?.activityAt).toBe(now - 3600_000);
	expect(row?.detail).toBe("Detail three");
});

/** #3089: every row stands, whatever Space a computer's sidebar seats it in;
 * the Spaces home hid one it seated nowhere. Seated rows come first. */
it("keeps a row no Space seats, after the seated ones", () => {
	model = {
		...model,
		hubs: [{ ...model.hubs[0], sessions: [...model.hubs[0].sessions, session("four", now - 1_000, "claude")] }],
	};
	const ids = homeRows(model).rows.map((view) => view.row.sessionId);
	expect(ids[ids.length - 1]).toBe("four");
	expect([...ids].sort()).toEqual(["four", "one", "three", "two"]);
	const unplaced = { ...model, layout: { placements: {}, desktop_order: [] } };
	expect(homeRows(unplaced).rows).toHaveLength(4);
});

it("prefers a known failure to another reachable hub's generic stop in either order", () => {
	const route = (hubId: string, reason?: string, reachable = true, limitResetsAtMs?: number) => ({
		hub: { ...model.hubs[0], hubId, reachable }, unique: true,
		session: {
			...session("one", now, "claude"),
			presentation: { displayState: "error" as const, turnFailure: reason ? { reason } : undefined, limitResetsAtMs },
		},
	});
	const generic = route("old");
	const known = route("current", "authentication_failed");
	for (const routes of [
		[generic, known], [known, generic],
		[route("newer", "future_reason"), known], [route("plain", "provider_error"), known],
	]) {
		expect(sessionStop(routes).failureText).toBe("Turn failed · sign-in not valid");
	}
	expect(sessionStop([generic, route("away", "authentication_failed", false)]).failureText).toBe("Turn failed");
	expect(sessionStop([route("old", undefined, true, now + 1000), route("new", "usage_limit")])).toEqual({
		limitResetsAtMs: now + 1000, failureText: "Usage limit reached",
	});
});

function headerFixture(limited: HubProbeSession) {
	const actions = {
		back: vi.fn(),
		transcript: vi.fn(),
		enableInput: vi.fn(),
		press: vi.fn(),
		type: vi.fn(),
		paste: vi.fn(),
		nativeKey: vi.fn(),
		draft: () => "",
		submit: vi.fn(),
		runCommand: vi.fn(),
		togglePanel: vi.fn(),
		openKeyStrip: vi.fn(),
		openSourceControl: vi.fn(),
	};
	const base = {
		machineLabel: "MacBook",
		trail: ["Work", "Dure"],
		session: limited,
		attached: {
			session_id: "one",
			attestation: "pinned",
			granted_capabilities: [],
			withheld_over_relay: [],
			role: "controller",
			terminal: {
				attachment_id: "a-1",
				terminal_epoch: "e1",
				through_output_seq: "0",
				state_revision: "0",
				initial_delivery_record_count: 0,
			},
		},
		panel: "none" as const,
		tray: [],
		history: [],
		haptics: false,
	};
	return { base, actions };
}

it.each([
	{ attention: "input_required", inputReason: "terminal_dialog" },
	{ attention: "error" },
] as const)("keeps a catalog limit without a reset across a live $attention observation", (observation) => {
	const limited = { ...session("one", now, "claude"), presentation: { displayState: "error" as const, atLimit: true as const } };
	const { base, actions } = headerFixture(limited);
	const stop = sessionStop([{ hub: model.hubs[0], session: limited, unique: true }]);
	const page = renderSessionScreen({ ...base, ...stop, now }, actions);
	const detail = () => page.querySelector(".session__detail")?.textContent;
	expect(detail()).toBe("Limit reached · Work · Dure");
	const runtime = { lifecycle: "running", activity: "waiting", revision: "1", turnCompletedCount: "1" } as const;
	paintSessionState(page, { session: limited, runtime: { ...runtime, ...observation } });
	expect(detail()).toBe("Limit reached · Work · Dure");
	paintSessionState(page, { session: limited, runtime: { ...runtime, activity: "working", attention: "none" } });
	paintSessionState(page, { session: limited, runtime: { ...runtime, attention: "error" } });
	expect(detail()).toBe("Turn failed · Work · Dure");
});

it("keeps a known limit reset ahead of a Host provider error until the agent works again (#4724)", () => {
	const agent = session("one", now, "claude");
	const { base, actions } = headerFixture(agent);
	const page = renderSessionScreen({ ...base, now, limitResetsAtMs: now + 600_000 }, actions);
	const limitDetail = `${recoveryText({ limitResetsAtMs: now + 600_000 }, now)} · Work · Dure`;
	expect(page.querySelector(".session__detail")?.textContent).toBe(limitDetail);
	paintSessionState(page, { session: agent, runtime: {
		lifecycle: "running", activity: "waiting", attention: "error", revision: "2", turnCompletedCount: "1",
		turnFailure: "provider_error",
	} });
	expect(page.querySelector(".session__detail")?.textContent).toBe(limitDetail);
	paintSessionState(page, { session: agent, runtime: {
		lifecycle: "running", activity: "working", attention: "none", revision: "3", turnCompletedCount: "1",
	} });
	paintSessionState(page, { session: agent, runtime: {
		lifecycle: "running", activity: "waiting", attention: "error", revision: "4", turnCompletedCount: "2",
		turnFailure: "provider_error",
	} });
	expect(page.querySelector(".session__detail")?.textContent).toBe("Turn failed · Work · Dure");
});

it("reads a reached usage limit for an agent in error and shows it in the session header while in the future (#2170)", () => {
	const future = now + 600_000;
	const limited: HubProbeSession = {
		...session("one", now, "claude"),
		presentation: { displayState: "error", limitResetsAtMs: future },
	};
	const idle: HubProbeSession = {
		...session("two", now, "claude"),
		presentation: { displayState: "waiting", limitResetsAtMs: future },
	};
	const reset = (key: string, reachable = true) => sessionStop(routesForRow({
		census: [], hubs: [{ ...model.hubs[0], reachable, sessions: [limited, idle] }],
	}, key)).limitResetsAtMs;
	expect(reset("one")).toBe(future);
	expect(reset("two")).toBeUndefined();
	expect(reset("one", false)).toBeUndefined();

	const { base, actions } = headerFixture(limited);
	const withFuture = renderSessionScreen({ ...base, limitResetsAtMs: future, now }, actions);
	expect(withFuture.querySelector(".session__detail")?.textContent).toBe(
		`${recoveryText({ limitResetsAtMs: future }, now)} · Work · Dure`,
	);
	paintSessionState(withFuture, { session: limited, runtime: {
		lifecycle: "running", activity: "waiting", attention: "error", revision: "1", turnCompletedCount: "1",
		turnFailure: "provider_error",
	} });
	expect(withFuture.querySelector(".session__detail")?.textContent).toBe(
		`${recoveryText({ limitResetsAtMs: future }, now)} · Work · Dure`,
	);
	const withPast = renderSessionScreen({ ...base, limitResetsAtMs: now - 1_000, now }, actions);
	expect(withPast.querySelector(".session__detail")?.textContent).toBe("Work · Dure");

	const failed = renderSessionScreen({ ...base, failureText: "Turn failed · sign-in not valid", now }, actions);
	expect(failed.querySelector(".session__detail")?.textContent).toBe("Turn failed · sign-\u2060in not valid · Work · Dure");
	paintSessionState(failed, { session: limited, runtime: {
		lifecycle: "running", activity: "waiting", attention: "error", revision: "1", turnCompletedCount: "1",
		turnFailure: "rate_limit",
	} });
	expect(failed.querySelector(".session__detail")?.textContent).toBe("Rate limited · Work · Dure");
	paintSessionState(failed, { session: limited, runtime: {
		lifecycle: "running", activity: "working", attention: "none", revision: "2", turnCompletedCount: "1",
	} });
	expect(failed.querySelector(".session__detail")?.textContent).toBe("Work · Dure");

	const atLimitDot = renderSessionScreen(
		{
			...base,
			runtime: {
				lifecycle: "running",
				activity: "waiting",
				attention: "error",
				revision: "1",
				turnCompletedCount: "1",
				turnFailure: "usage_limit",
			},
			now,
		},
		actions,
	);
	expect(atLimitDot.querySelector(".session__detail")?.textContent).toBe("Usage limit reached · Work · Dure");
	expect(atLimitDot.querySelector(".session__state")?.getAttribute("data-agent-tone")).toBe("attention");
});

it("keeps a resting terminal agent stopped at a usage limit on the attention state (#4724)", () => {
	const restingLimit: HubProbeSession = {
		...session("one", now, "claude"),
		lifecycle: "exited",
		ready: false,
		presentation: { displayState: "error", atLimit: true, restingSinceMs: now - 60_000 },
	};
	const restingError: HubProbeSession = {
		...session("two", now, "claude"),
		lifecycle: "exited",
		ready: false,
		presentation: { displayState: "error", restingSinceMs: now - 60_000 },
	};
	const rows = homeRows({
		census: [],
		hubs: [{ hubId: "h1", hubLabel: "Mac", reachable: true, sessions: [restingLimit, restingError] }],
		layout: { placements: {}, desktop_order: [] },
	}).rows;
	expect(homeRowDisplayState(rows.find((row) => row.row.sessionId === "one")!)).toBe("limit");
	expect(homeRowDisplayState(rows.find((row) => row.row.sessionId === "two")!)).toBe("error");
});
