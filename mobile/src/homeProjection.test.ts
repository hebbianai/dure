import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CensusModel } from "./censusView";
import type { HubProbeSession } from "./ipc";
import { homeRows } from "./homeProjection";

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
	const row = homeRows(model, now).rows.find((value) => value.row.sessionId === "three");
	expect(row?.row.source.kind).toBe("ssh");
	expect(row?.activityAt).toBe(now - 3600_000);
	expect(row?.detail).toBe("Detail three");
});

/** #3089: the Work list lists every row, whatever Space a computer's sidebar
 * seats it in; the Spaces home hid one it seated nowhere. */
it("keeps a row no Space seats when every row is asked for", () => {
	model = {
		...model,
		hubs: [{ ...model.hubs[0], sessions: [...model.hubs[0].sessions, session("four", now - 1_000, "claude")] }],
	};
	const seated = homeRows(model, now);
	expect(seated.rows.map((view) => view.row.sessionId)).not.toContain("four");
	expect(seated.hidden).toBe(1);
	const every = homeRows(model, now, true);
	expect(every.rows.map((view) => view.row.sessionId).sort()).toEqual(["four", "one", "three", "two"]);
	expect(every.hidden).toBe(0);
	// With no Space laid out, every row is listed either way.
	const unplaced = { ...model, layout: { placements: {}, desktop_order: [] } };
	expect(homeRows(unplaced, now).rows).toHaveLength(4);
	expect(homeRows(unplaced, now, true).rows).toHaveLength(4);
});
