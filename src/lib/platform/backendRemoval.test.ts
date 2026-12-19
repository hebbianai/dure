import { afterEach, describe, expect, it, vi } from "vitest";
import type {
	BackendRemovalOutcome,
	BackendRemovalPlan,
	BackendRemovalStage,
} from "@/lib/ipc/dureBackendRemoval";

const mocks = vi.hoisted(() => ({ removeBackend: vi.fn(), recheck: vi.fn() }));
vi.mock("@/lib/ipc/dureBackendRemoval", () => ({
	readDureBackendRemovalPlan: vi.fn(),
	removeDureBackend: mocks.removeBackend,
}));
vi.mock(
	import("@/lib/platform/backendCompatibilityStore"),
	async (importOriginal) => ({
		...(await importOriginal()),
		recheckBackends: mocks.recheck,
	}),
);

import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	backendRemoval,
	backendRemovalRefusal,
	folderInHome,
	forgetRefusedRemoval,
	removalFreesBytes,
	useBackendRemovalStore,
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
	leftovers?: BackendRemovalPlan["removes"]["leftovers"];
	chatRuntime?: BackendRemovalPlan["removes"]["chatRuntime"];
}): BackendRemovalPlan {
	return {
		token: "t-1",
		continues: false,
		linked: [],
		refusal: changes.code ? { code: changes.code, message: "why" } : null,
		stops: {
			agents: changes.agents === undefined ? [] : changes.agents,
			schedules: [],
			phones: [],
			teams: [],
		},
		removes: {
			releases: [{ name: "0.2.147+abc", bytes: 200 }],
			leftovers: changes.leftovers ?? [],
			chatRuntime: changes.chatRuntime ?? null,
		},
		app: null,
		keeps: {
			worktrees: { uncommitted: [], unread: [] },
			data: { path: "/home/a/.dure" },
			releases: { inUse: [], changed: [] },
		},
	};
}

describe("a backend's removal plan", () => {
	it("refuses while agents run, and names them only when the plan could list them", () => {
		expect(backendRemovalRefusal(plan({}))).toBeNull();
		const code = "backend_remove_agents_running";
		expect(backendRemovalRefusal(plan({ code, agents: [agent] }))).toBe(
			"agents",
		);
		expect(backendRemovalRefusal(plan({ code, agents: null }))).toBe("unknown");
	});

	it.each([
		["backend_remove_team_hosted", "team"],
		["backend_remove_app_installed", "app"],
		["backend_remove_update_first", "update"],
		["backend_remove_other_backend", "pinned"],
		["backend_remove_host_unsupported", "system"],
		["backend_remove_backend_silent", "silent"],
		["backend_remove_hung", "hung"],
		["backend_remove_release_broken", "broken"],
		["backend_remove_folder_linked", "linked"],
		["backend_remove_nothing_there", "gone"],
		["backend_remove_not_installed", "notInstalled"],
		["backend_remove_unknown", "unknown"],
		["a_code_this_app_is_too_old_for", "unknown"],
	])("reads %s as %s", (code, refusal) => {
		expect(backendRemovalRefusal(plan({ code }))).toBe(refusal);
	});

	it("says what it frees only when the server could size every part", () => {
		expect(removalFreesBytes(plan({ chatRuntime: { bytes: 50 } }))).toBe(250);
		// What an earlier cleanup left goes too.
		expect(
			removalFreesBytes(plan({ leftovers: [{ name: "old", bytes: 30 }] })),
		).toBe(230);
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
});

const NOTHING_STAYS = { inUse: [], changed: [], misplaced: [] };

describe("a removal from this window", () => {
	afterEach(() => {
		useBackendRemovalStore.setState({ runs: {} });
		useBackendCompatibilityStore.setState({ backends: [] });
		vi.clearAllMocks();
	});
	const runOf = () => useBackendRemovalStore.getState().runs.build;
	const failed = (
		changes: Partial<Extract<BackendRemovalOutcome, { kind: "failed" }>>,
	) => ({
		kind: "failed",
		code: "backend_remove_stopped",
		reason: null,
		message: "why",
		step: null,
		lost: [],
		...changes,
	});
	/** Carries a plan out that tells of `stages` and ends with `outcome`. */
	async function run(
		outcome: unknown,
		stages: readonly BackendRemovalStage[] = [],
	) {
		let late: (stage: BackendRemovalStage) => void = () => {};
		mocks.removeBackend.mockImplementation(async (_id, _token, onStage) => {
			late = onStage;
			for (const stage of stages) {
				onStage(stage);
				expect(runOf()).toEqual({ phase: "running", stage });
			}
			return outcome;
		});
		backendRemoval.remove({ profileId: "build", hostId: "ssh-1" }, "t-1");
		await vi.waitFor(() => expect(mocks.recheck).toHaveBeenCalledOnce());
		late("files");
	}

	it("says each step, then what stays on the server, and reads the backends anew", async () => {
		await run(
			{
				kind: "done",
				keptPath: "/home/a/.dure",
				untoldPhones: ["Pixel"],
				stays: NOTHING_STAYS,
				profilesLeft: [],
			},
			["settings", "files"],
		);
		expect(mocks.removeBackend).toHaveBeenCalledExactlyOnceWith(
			"build",
			"t-1",
			expect.any(Function),
		);
		expect(runOf()).toEqual({
			phase: "done",
			hostId: "ssh-1",
			keptPath: "/home/a/.dure",
			untoldPhones: ["Pixel"],
			stays: NOTHING_STAYS,
			profilesLeft: [],
		});
	});

	it("keeps where it stopped and what the backend has lost by then", async () => {
		const lost = [
			{ what: "service", command: "dure backend update build", there: false },
		];
		await run(failed({ step: "phones", lost: lost as never }), ["phones"]);
		expect(runOf()).toEqual({
			phase: "stopped",
			stage: "phones",
			lost,
			detail: "why",
		});
	});

	it("says that nothing changed only where the CLI knows it", async () => {
		// The CLI itself ended, so the last step it told of is all that is known.
		await run(failed({ code: "backend_update_failed" }), ["backend"]);
		expect(runOf()).toMatchObject({ phase: "stopped", stage: "backend" });
		mocks.recheck.mockClear();
		await run(failed({}));
		expect(runOf()).toMatchObject({ phase: "stopped", stage: null });
	});

	it.each([
		["backend_remove_plan_changed", null, "changed"],
		["backend_remove_token_expired", null, "changed"],
		// The plan had no refusal when the person looked.
		["backend_remove_agents_running", null, "changed"],
		["backend_remove_team_hosted", null, "changed"],
		["backend_remove_refused", "backend_remove_agents_running", "changed"],
		["backend_remove_refused", "backend_remove_older_in_way", "older"],
		["backend_remove_refused", "backend_remove_install_locked", "busy"],
		["backend_remove_refused", "backend_remove_path_readonly", "other"],
		["backend_remove_host_busy", null, "busy"],
		["backend_update_running", null, "busy"],
		["backend_remove_ssh_failed", null, "other"],
	])("reads %s (%s) as nothing removed: %s", async (code, reason, why) => {
		await run(failed({ code, reason }));
		expect(runOf()).toEqual({ phase: "refused", why, detail: "why" });
		forgetRefusedRemoval("build");
		expect(runOf()).toBeUndefined();
	});

	it("runs once at a time, and never forgets one that stopped halfway as a try that changed nothing", async () => {
		useBackendRemovalStore.setState({
			runs: { build: { phase: "running", stage: null } },
		});
		backendRemoval.remove({ profileId: "build", hostId: undefined }, "t-2");
		expect(mocks.removeBackend).not.toHaveBeenCalled();
		forgetRefusedRemoval("build");
		expect(runOf()).toBeDefined();
	});

	it("says nothing of a backend set up there since", () => {
		const there = (ids: readonly string[]) =>
			useBackendCompatibilityStore.setState({
				backends: ids.map((profileId) => ({
					profileId,
					remote: null,
					kind: "checking",
				})) as never,
			});
		there(["build"]);
		useBackendRemovalStore.setState({
			runs: {
				build: {
					phase: "done",
					hostId: "ssh-1",
					keptPath: null,
					untoldPhones: [],
					stays: NOTHING_STAYS,
					profilesLeft: [],
				},
			},
		});
		// Read again before its profile is gone.
		there(["build"]);
		expect(runOf()).toBeDefined();
		there([]);
		expect(runOf()).toBeDefined();
		there(["build"]);
		expect(runOf()).toBeUndefined();
	});
});
