import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	channels: [] as { onmessage: (value: unknown) => void }[],
}));
vi.mock("@tauri-apps/api/core", () => ({
	Channel: class {
		onmessage: (value: unknown) => void = () => {};
		constructor() {
			mocks.channels.push(this);
		}
	},
	invoke: mocks.invoke,
}));

import {
	backendRemovalPlanOf,
	readDureBackendRemovalPlan,
	removeDureBackend,
} from "@/lib/ipc/dureBackendRemoval";

beforeEach(() => {
	mocks.invoke.mockReset();
	mocks.channels.length = 0;
});

/** As `dure backend remove build --json` printed it, with parts the app
 * doesn't read. */
const REPORT = {
	schemaVersion: 1,
	apiVersion: "dure.backend-remove/v1",
	kind: "dure.backend.remove.plan",
	profileId: "build",
	backend: "answers",
	refusal: null,
	continues: null,
	app: null,
	linked: [],
	stops: {
		agents: [
			{
				sessionId: "s-1",
				name: null,
				provider: "claude",
				cwd: "/home/a/work",
				stateKnown: true,
			},
		],
		schedules: ["nightly"],
		phones: ["Pixel"],
		teams: [],
	},
	removes: {
		releases: [{ name: "0.2.156+a", bytes: 268, processes: 1 }],
		releasesChecked: true,
		leftovers: [],
		chatRuntime: { bytes: null },
		commands: ["dure"],
		service: true,
		providerSettings: ["~/.claude.json"],
	},
	here: { profiles: ["build", "build-2"] },
	keeps: {
		worktrees: { uncommitted: ["/home/a/work"], unread: [] },
		data: { path: "/home/a/.dure", bytes: 2 },
		releases: [
			{ name: "0.2.144+b", bytes: 1, uses: [], changed: false },
			{ name: "0.2.118+c", bytes: 1, uses: [], changed: true },
			{ name: "0.2.130+d", bytes: 1, uses: [{ use: "untold", by: [] }], changed: false },
		],
		skills: true,
		lingering: true,
		settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
	},
	token: "mxtvhe6w-0a1b",
};

describe("a removal's plan", () => {
	it("is read from the CLI's report", async () => {
		mocks.invoke.mockResolvedValue(REPORT);
		const read = await readDureBackendRemovalPlan("build");
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_removal_plan", {
			profileId: "build",
		});
		expect(read).toEqual({
			kind: "plan",
			plan: {
				token: "mxtvhe6w-0a1b",
				profilesHere: ["build", "build-2"],
				refusal: null,
				continues: false,
				app: null,
				linked: [],
				stops: REPORT.stops,
				removes: {
					releases: [{ name: "0.2.156+a", bytes: 268 }],
					leftovers: [],
					chatRuntime: { bytes: null },
					commands: ["dure"],
					service: true,
					providerSettings: ["~/.claude.json"],
				},
				keeps: {
					worktrees: REPORT.keeps.worktrees,
					data: { path: "/home/a/.dure" },
					releases: {
						inUse: ["0.2.144"],
						untold: ["0.2.130"],
						changed: ["0.2.118"],
					},
					skills: true,
					lingering: true,
					settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
				},
			},
		});
	});

	it("passes only the listed IDs to the plan command and forwards its preparation stages", async () => {
		const onStage = vi.fn();
		const agent = {
			...REPORT.stops.agents[0],
			overSsh: true,
			cannotStop: true,
		};
		const report = {
			...REPORT,
			canStopAgents: true,
			pausedSchedules: ["daily"],
			stoppedAgents: [REPORT.stops.agents[0]],
			stopTotal: 2,
			stopError: "Could not pause.",
			stops: { ...REPORT.stops, agents: [agent] },
		};
		mocks.invoke.mockResolvedValue(report);
		const answer = await readDureBackendRemovalPlan("build", {
			sessionIds: ["s-1"],
			onStage,
		});
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_removal_plan", {
			profileId: "build",
			stopAgents: ["s-1"],
			onStage: mocks.channels[0],
		});
		for (const stage of ["schedules", "files", "agents"])
			mocks.channels[0].onmessage({ stage });
		expect(onStage.mock.calls).toEqual([["schedules"], ["agents"]]);
		expect(answer).toMatchObject({
			kind: "plan",
			plan: {
				canStopAgents: true,
				pausedSchedules: ["daily"],
				stoppedAgents: REPORT.stops.agents,
				stopTotal: 2,
				stopError: "Could not pause.",
				stops: { agents: [agent] },
			},
		});
	});

	it("keeps what the server couldn't say unknown, never empty", () => {
		const stops = { agents: null, schedules: null, phones: null, teams: null };
		const plan = backendRemovalPlanOf({
			...REPORT,
			stops,
			continues: "rest",
			keeps: { ...REPORT.keeps, worktrees: null },
		});
		expect(plan).toMatchObject({
			stops,
			continues: true,
			keeps: { worktrees: null },
		});
		// A list with an entry that can't be read is no list.
		expect(
			backendRemovalPlanOf({
				...REPORT,
				stops: { ...REPORT.stops, agents: [{ sessionId: 1 }] },
			})?.stops.agents,
		).toBeNull();
	});

	it.each([
		["another report", { ...REPORT, kind: "dure.backend.remove.done" }],
		["no releases", { ...REPORT, removes: {} }],
		["a refusal without a code", { ...REPORT, refusal: {} }],
		["no report", "text"],
	])("is none in %s", async (_what, answer) => {
		mocks.invoke.mockResolvedValue(answer);
		expect((await readDureBackendRemovalPlan("build")).kind).toBe("unread");
	});

	it("says when the server gave no connection, and any other failure apart from it", async () => {
		mocks.invoke.mockRejectedValue({
			code: "backend_remove_ssh_failed",
			message: "no route",
		});
		expect(await readDureBackendRemovalPlan("build")).toEqual({
			kind: "unreachable",
			message: "no route",
		});
		mocks.invoke.mockRejectedValue({
			code: "backend_profiles_selection_not_found",
			message: "gone",
		});
		expect((await readDureBackendRemovalPlan("build")).kind).toBe("forgotten");
		mocks.invoke.mockRejectedValue({ code: "other", message: "why" });
		expect(await readDureBackendRemovalPlan("build")).toEqual({
			kind: "unread",
			message: "why",
		});
	});
});

describe("carrying it out", () => {
	it("tells each step it knows, then what stays and who hasn't heard", async () => {
		const stages: string[] = [];
		mocks.invoke.mockImplementation(async () => {
			for (const stage of ["settings", "later", "files"])
				mocks.channels[0]?.onmessage({ stage });
			return {
				keeps: {
					data: "/home/a/.dure",
					releases: [
						{ name: "0.2.144+b", uses: [] },
						{ name: "0.2.130+d", uses: [{ use: "untold", by: [] }] },
					],
					changedReleases: ["0.2.118+c"],
					misplaced: ["/home/a/.local/x"],
					lingering: true,
					settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
				},
				untoldPhones: ["Pixel"],
				profilesLeft: ["build-2"],
			};
		});
		expect(
			await removeDureBackend("build", "t-1", (stage) => stages.push(stage)),
		).toEqual({
			kind: "done",
			keptPath: "/home/a/.dure",
			untoldPhones: ["Pixel"],
			stays: {
				inUse: ["0.2.144"],
				untold: ["0.2.130"],
				changed: ["0.2.118"],
				misplaced: ["/home/a/.local/x"],
				lingering: true,
				settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
			},
			profilesLeft: ["build-2"],
		});
		expect(stages).toEqual(["settings", "files"]);
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_remove", {
			profileId: "build",
			token: "t-1",
			onStage: mocks.channels[0],
		});
	});

	it("keeps how far a failed one got, and what brings the backend back", async () => {
		mocks.invoke.mockRejectedValue({
			code: "backend_remove_stopped",
			message: "it stopped",
			removal: {
				step: "phones",
				reason: null,
				lost: [
					{ what: "settings", command: "dure integration install", there: true },
					{ what: "phones", command: null, there: false },
				],
			},
		});
		expect(await removeDureBackend("build", "t-1", () => {})).toEqual({
			kind: "failed",
			code: "backend_remove_stopped",
			reason: null,
			message: "it stopped",
			step: "phones",
			lost: [
				{ what: "settings", command: "dure integration install", there: true },
				{ what: "phones", command: null, there: false },
			],
		});
	});
});
