// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
	BackendRemovalOutcome,
	BackendRemovalPlan,
	BackendRemovalStage,
	RemovalLoss,
} from "@/lib/ipc/dureBackendRemoval";

const mocks = vi.hoisted(() => ({
	readPlan: vi.fn(),
	removeBackend: vi.fn(),
	recheck: vi.fn(),
	listSchedules: vi.fn(),
	putSchedule: vi.fn(),
	scheduleClient: vi.fn(),
}));
vi.mock("@/lib/ipc/dureSchedule", () => ({
	createScheduleClient: mocks.scheduleClient.mockImplementation(() => ({
		list: mocks.listSchedules,
		put: mocks.putSchedule,
	})),
}));
vi.mock("@/lib/ipc/dureBackendRemoval", () => ({
	readDureBackendRemovalPlan: mocks.readPlan,
	removeDureBackend: mocks.removeBackend,
}));
vi.mock(
	import("@/lib/platform/backendCompatibilityStore"),
	async (importOriginal) => ({
		...(await importOriginal()),
		recheckBackends: mocks.recheck,
	}),
);

import { useBackendActionStore } from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	backendRemoval,
	backendRemovalRefusal,
	type BackendRemovalRun,
	dismissKeptBackendNote,
	folderInHome,
	forgetNotBegunRemoval,
	removalFreesBytes,
	shownBackendRemoval,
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
		profilesHere: ["build"],
		continues: false,
		linked: [],
		refusal: changes.code ? { code: changes.code, message: "why" } : null,
		stops: {
			agents: changes.agents === undefined ? [] : changes.agents,
			schedules: [],
			phones: ["Pixel"],
			teams: [],
		},
		removes: {
			releases: [{ name: "0.2.147+abc", bytes: 200 }],
			leftovers: changes.leftovers ?? [],
			commands: ["dure"],
			service: true,
			providerSettings: [],
			chatRuntime: changes.chatRuntime ?? null,
		},
		app: null,
		keeps: {
			worktrees: { uncommitted: [], unread: [] },
			data: { path: "/home/a/.dure" },
			releases: { inUse: ["0.2.144"], untold: [], changed: [] },
			skills: false,
			lingering: true,
			settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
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

	it("is unknown while a list it needs couldn't be read, also without a refusal", () => {
		expect(backendRemovalRefusal(plan({ agents: null }))).toBe("unknown");
		// The rest of a removal has nothing more to stop.
		expect(
			backendRemovalRefusal({ ...plan({ agents: null }), continues: true }),
		).toBeNull();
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

const NOTHING_STAYS = {
	inUse: [],
	untold: [],
	changed: [],
	misplaced: [],
	lingering: false,
	settingsCopies: [],
};
const SERVICE: RemovalLoss = {
	what: "service",
	command: "dure backend update build",
	there: false,
};
const SETTINGS: RemovalLoss = {
	what: "settings",
	command: "dure integration install",
	there: true,
};

describe("a removal", () => {
	afterEach(() => {
		useBackendRemovalStore.setState({
			runs: {},
			notBegun: {},
			notForgotten: {},
			stillPaused: {},
		});
		useBackendActionStore.setState({ runs: {} });
		useBackendCompatibilityStore.setState({ backends: [] });
		vi.clearAllMocks();
	});
	const runOf = () => useBackendRemovalStore.getState().runs.build;
	const notBegun = () => useBackendRemovalStore.getState().notBegun.build;
	const build = { host: "build.example.test", port: 22, user: "dure" };
	const gpu = { ...build, host: "gpu.example.test" };
	const there = (kind: string | null, remote: typeof build | null = null) =>
		useBackendCompatibilityStore.setState({
			backends: (kind === null
				? []
				: [{ profileId: "build", remote, kind }]) as never,
		});
	const act = (phase: "running" | "done" | "failed", action = "update") =>
		useBackendActionStore.setState({
			runs: { build: { action, phase, basis: "" } } as never,
		});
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
	const DONE = {
		kind: "done",
		keptPath: "/home/a/.dure",
		untoldPhones: ["Pixel"],
		stays: NOTHING_STAYS,
		profilesLeft: [],
	};
	/** Carries a plan out that tells of `stages` and ends with `outcome`. */
	async function run(
		outcome: unknown,
		stages: readonly BackendRemovalStage[] = [],
	) {
		mocks.recheck.mockClear();
		let late: (stage: BackendRemovalStage) => void = () => {};
		mocks.removeBackend.mockImplementation(async (_id, _token, onStage) => {
			late = onStage;
			for (const stage of stages) {
				onStage(stage);
				expect(runOf()).toMatchObject({ phase: "running", stage });
			}
			return outcome;
		});
		backendRemoval.remove({ profileId: "build", hostId: "ssh-1" }, plan({}));
		await vi.waitFor(() => expect(mocks.recheck).toHaveBeenCalledOnce());
		late("files");
	}

	describe("the schedules it paused", () => {
		const schedule = (scheduleId: string, enabled: boolean) => ({
			scheduleId,
			revision: 4,
			name: scheduleId,
			enabled,
			expression: "0 9 * * *",
			timezone: "UTC",
			runTemplate: { prompt: "p" },
		});
		const listed = (...schedules: ReturnType<typeof schedule>[]) =>
			mocks.listSchedules.mockResolvedValue({
				authority: "route",
				schedules,
				complete: true,
			});
		const stillPaused = () =>
			useBackendRemovalStore.getState().stillPaused.build;

		it("turns on only the ones it paused that are still off, on that backend", async () => {
			listed(
				schedule("daily", false),
				schedule("on-again", true),
				schedule("paused-by-the-person", false),
			);
			mocks.putSchedule.mockResolvedValue({});
			await backendRemoval.resumeSchedules("build", [
				"daily",
				"on-again",
				"deleted",
			]);
			expect(mocks.scheduleClient).toHaveBeenCalledWith({ profileId: "build" });
			expect(mocks.putSchedule).toHaveBeenCalledExactlyOnceWith(
				expect.objectContaining({
					scheduleId: "daily",
					enabled: true,
					expectedRevision: 4,
					expression: "0 9 * * *",
				}),
				"route",
			);
			expect(stillPaused()).toBeUndefined();
		});

		it("goes on after one that is refused, and says why until the next try", async () => {
			listed(schedule("daily", false), schedule("nightly", false));
			mocks.putSchedule
				.mockRejectedValueOnce(new Error("its agent has ended"))
				.mockResolvedValueOnce({});
			await backendRemoval.resumeSchedules("build", ["daily", "nightly"]);
			expect(mocks.putSchedule).toHaveBeenCalledTimes(2);
			expect(stillPaused()).toBe("daily: its agent has ended");
			forgetNotBegunRemoval("build");
			expect(stillPaused()).toBeUndefined();
			mocks.listSchedules.mockRejectedValue(new Error("no route"));
			await backendRemoval.resumeSchedules("build", ["daily"]);
			expect(stillPaused()).toBe("no route");
		});

		it("turns them on again when the confirmed removal changed nothing, and not when it is done", async () => {
			listed(schedule("daily", false));
			mocks.putSchedule.mockResolvedValue({});
			const confirm = (outcome: unknown) => {
				mocks.recheck.mockClear();
				mocks.removeBackend.mockResolvedValue(outcome);
				backendRemoval.remove(
					{ profileId: "build", hostId: "ssh-1" },
					plan({}),
					["daily"],
				);
				return vi.waitFor(() => expect(mocks.recheck).toHaveBeenCalledOnce());
			};
			await confirm(DONE);
			expect(mocks.listSchedules).not.toHaveBeenCalled();
			await confirm(failed({ code: "backend_remove_token_expired" }));
			await vi.waitFor(() =>
				expect(mocks.putSchedule).toHaveBeenCalledOnce(),
			);
		});
	});

	describe("shownBackendRemoval", () => {
		const backend = { profileId: "build", kind: "unreachable", remote: build } as const;
		const runs: BackendRemovalRun[] = [
			{ phase: "running", stage: null, lost: [] },
			{ phase: "done", ...DONE, hostId: "ssh-1", maybeUntoldPhones: [] },
			{
				phase: "stopped",
				stage: "files",
				goesOn: true,
				lost: [],
				detail: "why",
				confirmed: { hostId: "ssh-1", keptPath: null, phones: [], stays: NOTHING_STAYS },
			},
			{ phase: "kept", lost: [SERVICE] },
		];

		it.each(runs)("shows a $phase removal unless the SSH addresses differ", (run) => {
			const saved = { ...run, remote: { ...build } };
			expect(shownBackendRemoval(backend, saved)).toBe(saved);
			expect(shownBackendRemoval(backend, run)).toBe(run);
			expect(shownBackendRemoval({ ...backend, remote: null }, saved)).toBe(saved);
			for (const remote of [gpu, { ...build, port: 2222 }, { ...build, user: "other" }]) {
				expect(shownBackendRemoval({ ...backend, remote }, saved)).toBeUndefined();
			}
		});
	});

	it("keeps the address it started with when the profile changes during removal", async () => {
		there("current", build);
		const ending = run(DONE, ["settings"]);
		const running = runOf();
		there("current", gpu);
		await ending;
		expect(running).toMatchObject({ phase: "running", remote: build });
		expect(runOf()).toMatchObject({ phase: "done", remote: build });
	});

	it("only the original server can finish its removal by itself or clear its receipt", async () => {
		there("unreachable", build);
		await run(failed({ step: "files" }));
		const stopped = runOf();
		there("gone", gpu);
		expect(runOf()).toBe(stopped);
		expect(stopped).toMatchObject({
			phase: "stopped", remote: build, confirmed: { remote: build },
		});
		there("gone", build);
		const done = runOf();
		expect(done).toMatchObject({ phase: "done", remote: build });
		there("current", gpu);
		expect(runOf()).toBe(done);
	});

	it("only the original backend coming back can turn its stopped removal into a kept note", async () => {
		there("unreachable", build);
		await run(failed({ step: "service", lost: [SERVICE, SETTINGS] }));
		const stopped = runOf();
		there("current", gpu);
		expect(runOf()).toBe(stopped);
		act("running");
		act("done");
		expect(runOf()).toBe(stopped);
		there("current", build);
		expect(runOf()).toEqual({ phase: "kept", remote: build, lost: [SERVICE, SETTINGS] });
		act("running");
		act("done");
		expect(runOf()).toEqual({ phase: "kept", remote: build, lost: [SETTINGS] });
	});

	it("does not count what an earlier server lost when removing its replacement", async () => {
		there("current", build);
		await run(failed({ step: "service", lost: [SERVICE] }));
		there("current", gpu);
		await run(failed({ step: "phones", lost: [SETTINGS] }));
		expect(runOf()).toMatchObject({ remote: gpu, lost: [SETTINGS] });
	});

	it("says each step, then what stays on the server, and reads the backends anew", async () => {
		await run(DONE, ["settings", "files"]);
		expect(mocks.removeBackend).toHaveBeenCalledExactlyOnceWith(
			"build",
			"t-1",
			expect.any(Function),
		);
		const { kind: _kind, ...done } = DONE;
		expect(runOf()).toEqual({
			phase: "done",
			hostId: "ssh-1",
			maybeUntoldPhones: [],
			...done,
		});
	});

	it("keeps where it stopped and what the backend has lost, over every try", async () => {
		await run(
			failed({
				step: "service",
				reason: "backend_remove_failed",
				lost: [SERVICE, SETTINGS],
			}),
		);
		expect(runOf()).toMatchObject({
			phase: "stopped",
			stage: "service",
			goesOn: false,
			lost: [SERVICE, SETTINGS],
			detail: "why",
		});
		// The next plan no longer finds what the first try took.
		const phones = { what: "phones", command: null, there: false } as const;
		await run(failed({ step: "phones", lost: [phones] }));
		expect(runOf()).toMatchObject({
			stage: "phones",
			lost: [SERVICE, SETTINGS, phones],
		});
		// A try that changes nothing takes nothing of that away.
		await run(failed({ code: "backend_remove_host_busy" }));
		expect(notBegun()).toEqual({ why: "busy", detail: "why" });
		expect(runOf()).toMatchObject({ phase: "stopped", stage: "phones" });
		// Once its files go there is no backend left to keep.
		await run(failed({ step: "files", reason: "backend_remove_files_left" }));
		expect(runOf()).toMatchObject({ stage: "files", goesOn: false, lost: [] });
		expect(notBegun()).toBeUndefined();
	});

	it("never says as a fact what a lost connection can't tell", async () => {
		// The server finishes its files by itself.
		await run(failed({ step: "files" }));
		expect(runOf()).toMatchObject({ stage: "files", goesOn: true });
		// The CLI itself ended, so the last step it told of is all that is known.
		await run(failed({ code: "backend_update_failed" }), ["backend"]);
		expect(runOf()).toMatchObject({ phase: "stopped", stage: "backend" });
		await run(failed({}));
		expect(runOf()).toMatchObject({ phase: "stopped", stage: null });
	});

	it("is through when the server finished it by itself, with what the person was shown", async () => {
		there("unreachable");
		await run(failed({ step: "files" }));
		there("gone");
		expect(runOf()).toEqual({
			phase: "done",
			hostId: "ssh-1",
			keptPath: "/home/a/.dure",
			untoldPhones: [],
			maybeUntoldPhones: ["Pixel"],
			// As the plan said, since the server's own report was lost.
			stays: {
				...NOTHING_STAYS,
				inUse: ["0.2.144"],
				lingering: true,
				settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
			},
			profilesLeft: ["build"],
		});
		// What couldn't be deleted there isn't through because its command is gone.
		there("unreachable");
		await run(failed({ step: "files", reason: "backend_remove_files_left" }));
		there("gone");
		expect(runOf()).toMatchObject({ phase: "stopped", goesOn: false });
	});

	describe("a look at a server that may still finish by itself", () => {
		const left = (bytes: number) => ({
			kind: "plan",
			plan: { ...plan({ chatRuntime: { bytes } }), continues: true },
		});
		const nothing = {
			kind: "plan",
			plan: plan({ code: "backend_remove_nothing_there" }),
		};
		async function look(...reads: unknown[]) {
			await run(failed({ step: "files" }));
			mocks.recheck.mockClear();
			mocks.readPlan.mockReset();
			for (const read of reads) mocks.readPlan.mockResolvedValueOnce(read);
			vi.useFakeTimers();
			try {
				const looked = backendRemoval.lookAgain("build");
				await vi.runAllTimersAsync();
				await looked;
			} finally {
				vi.useRealTimers();
			}
			expect(mocks.readPlan).toHaveBeenCalledTimes(reads.length);
			expect(mocks.recheck).toHaveBeenCalledOnce();
		}

		it("says that it finished once nothing is there", async () => {
			await look(nothing);
			expect(runOf()).toMatchObject({ phase: "done", profilesLeft: ["build"] });
			await look(left(50), nothing);
			expect(runOf()).toMatchObject({ phase: "done" });
		});

		it("says that it stopped only when nothing more goes meanwhile", async () => {
			await look(left(50), left(20));
			expect(runOf()).toMatchObject({ phase: "stopped", goesOn: true });
			// A server may wait a while for its programs before it goes on.
			await look(left(20), left(20), left(20), left(20), left(10));
			expect(runOf()).toMatchObject({ phase: "stopped", goesOn: true });
			await look(left(20), left(20), left(20), left(20), left(20));
			expect(runOf()).toMatchObject({ phase: "stopped", goesOn: false });
		});

		it("says nothing new when the server can't be read", async () => {
			await look({ kind: "unreachable", message: "" });
			expect(runOf()).toMatchObject({ phase: "stopped", goesOn: true });
		});
	});

	it("is through also when the connection ended before the files, once the backend is gone", async () => {
		there("current");
		await run(failed({ step: "backend", lost: [SETTINGS] }), ["backend"]);
		expect(runOf()).toMatchObject({ phase: "stopped", stage: "backend" });
		there("gone");
		expect(runOf()).toMatchObject({
			phase: "done",
			maybeUntoldPhones: ["Pixel"],
		});
	});

	it.each([
		["the server's files", "files"],
		["no step at all", null],
	] as const)("proves nothing by a backend that was gone before the try reached %s", async (_what, step) => {
		there("gone");
		await run(failed({ step }));
		there("gone");
		expect(runOf()).toMatchObject({ phase: "stopped", stage: step });
	});

	it.each([
		["backend_remove_plan_changed", null, "changed"],
		["backend_remove_token_expired", null, "old"],
		["backend_remove_token_spent", null, "old"],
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
		expect(notBegun()).toEqual({ why, detail: "why" });
		expect(runOf()).toBeUndefined();
		forgetNotBegunRemoval("build");
		expect(notBegun()).toBeUndefined();
	});

	it("runs once at a time, and only with a token", async () => {
		useBackendRemovalStore.setState({
			runs: { build: { phase: "running", stage: null, lost: [] } },
		});
		const subject = { profileId: "build", hostId: undefined };
		backendRemoval.remove(subject, plan({}));
		useBackendRemovalStore.setState({ runs: {} });
		backendRemoval.remove(subject, { ...plan({}), token: null });
		expect(mocks.removeBackend).not.toHaveBeenCalled();
	});

	describe("of a backend that goes on", () => {
		it("makes way for an update, which brings the start at boot back, and keeps the rest until it is put away", async () => {
			there("current");
			await run(failed({ step: "service", lost: [SERVICE, SETTINGS] }));
			act("running");
			expect(runOf()).toEqual({ phase: "kept", lost: [SERVICE, SETTINGS] });
			act("failed");
			expect(runOf()).toEqual({ phase: "kept", lost: [SERVICE, SETTINGS] });
			act("running");
			act("done");
			expect(runOf()).toEqual({ phase: "kept", lost: [SETTINGS] });
			dismissKeptBackendNote("build");
			expect(runOf()).toBeUndefined();
		});

		it("leaves nothing to say where it lost nothing, and never hides a later action's words", async () => {
			await run(failed({ code: "backend_remove_host_busy" }));
			act("running");
			expect(notBegun()).toBeUndefined();
			await run(failed({ step: "backend" }));
			act("failed");
			act("running");
			expect(runOf()).toBeUndefined();
		});

		it("is no dismissal while it is still stopped halfway", async () => {
			await run(failed({ step: "service", lost: [SERVICE] }));
			dismissKeptBackendNote("build");
			forgetNotBegunRemoval("build");
			expect(runOf()).toMatchObject({ phase: "stopped" });
		});

		it("says what it lacks once it answers again", async () => {
			there("unreachable");
			await run(failed({ step: "phones", lost: [SETTINGS] }));
			there("current");
			expect(runOf()).toEqual({ phase: "kept", lost: [SETTINGS] });
		});
	});

	it("says nothing of a backend set up there since, also as the profile that was left", async () => {
		there("current");
		await run(DONE);
		// Read again before its profile is gone.
		there("current");
		expect(runOf()).toMatchObject({ phase: "done" });
		there(null);
		expect(runOf()).toMatchObject({ phase: "done" });
		there("current");
		expect(runOf()).toBeUndefined();

		for (const again of ["current", "waiting", "replaced"]) {
			await run({ ...DONE, profilesLeft: ["build"] });
			there("gone");
			expect(runOf()).toMatchObject({ phase: "done" });
			there(again);
			expect(runOf()).toBeUndefined();
		}

		// Stopped in its files, and set up again.
		there("gone");
		await run(failed({ step: "files", reason: "backend_remove_files_left" }));
		there("current");
		expect(runOf()).toBeUndefined();
	});

	it("stays known over a restart while it is halfway, and nothing else does", async () => {
		const kept = () =>
			JSON.parse(localStorage.getItem("dure-backend-removals") ?? "{}").state
				?.runs;
		await run(failed({ step: "service", lost: [SERVICE] }));
		await vi.waitFor(() =>
			expect(kept()?.build).toMatchObject({
				phase: "stopped",
				lost: [SERVICE],
			}),
		);
		const stored = localStorage.getItem("dure-backend-removals") as string;
		useBackendRemovalStore.setState({ runs: {} });
		localStorage.setItem("dure-backend-removals", stored);
		await useBackendRemovalStore.persist.rehydrate();
		expect(runOf()).toMatchObject({ phase: "stopped", stage: "service" });

		await run(DONE);
		await vi.waitFor(() => expect(kept()).toEqual({}));
		// Whatever else lies there is no removal.
		localStorage.setItem(
			"dure-backend-removals",
			JSON.stringify({
				version: 1,
				state: {
					runs: { a: { phase: "done" }, b: null, c: { phase: "kept" } },
				},
			}),
		);
		await useBackendRemovalStore.persist.rehydrate();
		expect(useBackendRemovalStore.getState().runs).toEqual({});
	});
});
