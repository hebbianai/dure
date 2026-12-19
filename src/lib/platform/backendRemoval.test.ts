import { describe, expect, it } from "vitest";
import {
	type BackendRemovalPlan,
	backendRemovalRefusal,
	folderInHome,
	removalFreesBytes,
	removalLeft,
} from "@/lib/platform/backendRemoval";

const agent = {
	sessionId: "s-1",
	provider: "claude",
	cwd: "/home/a/work",
	name: null,
	stateKnown: true,
};

function plan(changes: {
	code?: string;
	agents?: BackendRemovalPlan["stops"]["agents"];
	releases?: BackendRemovalPlan["removes"]["releases"];
	chatRuntime?: BackendRemovalPlan["removes"]["chatRuntime"];
}): BackendRemovalPlan {
	return {
		refusal: changes.code ? { code: changes.code, message: "why" } : null,
		stops: {
			agents: changes.agents ?? [],
			schedules: [],
			phones: [],
			teams: [],
		},
		removes: {
			releases: changes.releases ?? [{ name: "0.2.147+abc", bytes: 200 }],
			chatRuntime: changes.chatRuntime ?? null,
		},
		app: null,
		keeps: {
			worktrees: { uncommitted: [], unread: [] },
			data: { path: "/home/a/.dure" },
		},
	};
}

describe("a backend's removal plan", () => {
	it("is no refusal while agents run, as the person can tick that they stop", () => {
		expect(backendRemovalRefusal(plan({}))).toBeNull();
		const running = { code: "backend_remove_agents_running" };
		expect(
			backendRemovalRefusal(plan({ ...running, agents: [agent] })),
		).toBeNull();
		// A plan that couldn't list them never offers to stop them.
		const unlisted = plan(running);
		expect(
			backendRemovalRefusal({
				...unlisted,
				stops: { ...unlisted.stops, agents: null },
			}),
		).toBe("unknown");
	});

	it.each([
		["backend_remove_team_hosted", "team"],
		["backend_remove_app_installed", "app"],
		["backend_remove_update_first", "update"],
		["backend_remove_other_backend", "pinned"],
		["backend_remove_host_unsupported", "system"],
		["backend_remove_unknown", "unknown"],
		["a_code_this_app_is_too_old_for", "unknown"],
	])("reads %s as %s", (code, refusal) => {
		expect(backendRemovalRefusal(plan({ code }))).toBe(refusal);
	});

	it("says what it frees only when the server could size every part", () => {
		expect(removalFreesBytes(plan({ chatRuntime: { bytes: 50 } }))).toBe(250);
		expect(removalFreesBytes(plan({}))).toBe(200);
		expect(
			removalFreesBytes(plan({ chatRuntime: { bytes: null } })),
		).toBeNull();
	});

	it("names a folder from the home that holds what stays", () => {
		expect(folderInHome("/home/a/work/shop", "/home/a/.dure")).toBe(
			"~/work/shop",
		);
		expect(folderInHome("/home/a", "/home/a/.dure")).toBe("~");
		expect(folderInHome("/home/ab/work", "/home/a/.dure")).toBe(
			"/home/ab/work",
		);
		expect(folderInHome("/srv/shop", undefined)).toBe("/srv/shop");
	});

	it("says what a removal that stopped leaves on the server", () => {
		expect(
			["agents", "settings", "service"].map((stage) =>
				removalLeft(stage as "agents"),
			),
		).toEqual(["running", "running", "running"]);
		expect(removalLeft("backend")).toBe("stopped");
		expect(removalLeft("files")).toBe("files");
	});
});
