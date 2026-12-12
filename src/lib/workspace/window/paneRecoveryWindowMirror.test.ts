// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HmuxPaneRecoveryReport } from "@/lib/terminal/hmuxPaneHealthStore";
import { mainWindowMirrorBus } from "@/test/mainWindowMirrorBus";

const COALESCE_MS = 100;
const REPEAT_MS = 10_000;
const FRESHNESS_MS = 90_000;
const PANE = "space:agent:one";
const OTHER_PANE = "space:agent:two";

/** One window's own copy of the modules: windows share no memory. */
async function openWindow() {
	vi.resetModules();
	const [
		paneHealth,
		{ recoverPanesInTurn },
		{ paneRecoveryWindowMirror, RESTORED_SESSION_WAIT_MS },
	] = await Promise.all([
		import("@/lib/terminal/hmuxPaneHealthStore"),
		import("@/lib/sessions/managed/recoverPanesInTurn"),
		import("./paneRecoveryWindowMirror"),
	]);
	const says = (paneHealthId = PANE) => {
		const health = paneHealth.getHmuxPaneHealth(paneHealthId);
		return health && `${health.state}: ${health.reason}`;
	};
	return {
		...paneHealth,
		recoverPanesInTurn,
		sessionWaitMs: RESTORED_SESSION_WAIT_MS,
		mirror: paneRecoveryWindowMirror,
		says,
	};
}

const stops: Array<() => void> = [];

async function twoWindows() {
	const bus = mainWindowMirrorBus<HmuxPaneRecoveryReport[]>();
	const main = await openWindow();
	const second = await openWindow();
	stops.push(main.mirror.publish(bus.transport));
	stops.push(second.mirror.follow(bus.transport));
	await vi.advanceTimersByTimeAsync(COALESCE_MS);
	const settle = () => vi.advanceTimersByTimeAsync(COALESCE_MS);
	return { ...bus, main, second, settle };
}

const frame = (terminalEpoch: string) =>
	({ kind: "frame_received", terminalEpoch, sequence: "1" }) as const;

beforeEach(() => {
	vi.useFakeTimers();
});

afterEach(async () => {
	for (const stop of stops.splice(0).reverse()) stop();
	await vi.advanceTimersByTimeAsync(0);
	vi.useRealTimers();
});

describe("a pane in another window", () => {
	it("says it is recovering until its turn in the main window ends", async () => {
		const { main, second, settle } = await twoWindows();
		const seen: unknown[] = [];
		const recovery = main.recoverPanesInTurn(
			["agent:one", "agent:two"].map((panelId) => ({
				desktopId: "space",
				panelId,
			})),
			"automatic_reboot_recovery",
			async ({ panelId }) => {
				await settle();
				seen.push([second.says(PANE), second.says(OTHER_PANE)]);
				// The pane's view there turns to the new session.
				second.replaceHmuxPaneSession(`space:${panelId}`);
				return true;
			},
		);
		await recovery;
		await settle();

		const recovering = "recovering: automatic_reboot_recovery";
		expect(seen).toEqual([
			[recovering, recovering],
			[undefined, recovering],
		]);
		expect([second.says(PANE), second.says(OTHER_PANE)]).toEqual([
			undefined,
			undefined,
		]);
	});

	it("goes on saying it until its pane shows the session that was brought back", async () => {
		const { main, second, settle } = await twoWindows();
		const recoveries = [PANE, OTHER_PANE].map((pane) =>
			main.beginHmuxPaneRecovery(pane, "reboot"),
		);
		await settle();
		// One pane's view has already turned to its new session.
		second.replaceHmuxPaneSession(PANE);
		expect(second.says(PANE)).toBe("recovering: reboot");
		for (const recovery of recoveries) recovery.restored();
		await settle();
		expect([main.says(PANE), main.says(OTHER_PANE)]).toEqual([
			undefined,
			undefined,
		]);
		expect(second.says(PANE)).toBeUndefined();
		expect(second.says(OTHER_PANE)).toBe("recovering: reboot");
		// The main window goes on naming it, and its pane's view may remount.
		main.beginHmuxPaneRecovery(PANE, "restore_all").end();
		second.clearHmuxPaneHealth(OTHER_PANE);
		await settle();
		expect(second.says(OTHER_PANE)).toBe("recovering: reboot");
		second.replaceHmuxPaneSession(OTHER_PANE);
		expect(second.says(OTHER_PANE)).toBeUndefined();
	});

	it("waits for that session when the main window's own pane shows it first", async () => {
		const { main, second, settle } = await twoWindows();
		const recovery = main.beginHmuxPaneRecovery(PANE, "reboot");
		await settle();
		main.publishHmuxPaneHealthObservation(PANE, frame("successor"));
		main.publishHmuxPaneHealthObservation(PANE, {
			kind: "connection",
			state: "recovering",
		});
		main.clearHmuxPaneHealth(PANE);
		await settle();
		recovery.restored();
		await settle();
		expect(second.says()).toBe("recovering: reboot");
		second.replaceHmuxPaneSession(PANE);
		expect(second.says()).toBeUndefined();
	});

	it("waits for that session only so long, and never over a newer recovery", async () => {
		const { main, second, settle } = await twoWindows();
		const recoveries = [PANE, OTHER_PANE].map((pane) =>
			main.beginHmuxPaneRecovery(pane, "reboot"),
		);
		await settle();
		for (const recovery of recoveries) recovery.restored();
		await settle();
		main.beginHmuxPaneRecovery(PANE, "restore_all");
		await settle();
		expect(second.says(PANE)).toBe("recovering: restore_all");
		expect(second.says(OTHER_PANE)).toBe("recovering: reboot");

		await vi.advanceTimersByTimeAsync(second.sessionWaitMs);
		expect(second.says(PANE)).toBe("recovering: restore_all");
		expect(second.says(OTHER_PANE)).toBeUndefined();
	});

	it("waits for nothing when a turn changed nothing, however often it comes", async () => {
		const { main, second, settle } = await twoWindows();
		const pane = { desktopId: "space", panelId: "agent:one" };
		const seen: unknown[] = [];
		for (let turn = 0; turn < 3; turn += 1) {
			await main.recoverPanesInTurn([pane], "reboot", async () => {
				await settle();
				seen.push(second.says());
				return false;
			});
			await settle();
			seen.push(second.says());
		}
		const turn = ["recovering: reboot", undefined];
		expect(seen).toEqual([...turn, ...turn, ...turn]);
	});

	it("says why the recovery gave up, until it begins again", async () => {
		const { main, second, settle } = await twoWindows();
		const first = main.beginHmuxPaneRecovery(PANE, "reboot");
		await settle();
		first.fail("refused");
		await settle();
		expect(second.says()).toBe("error: refused");

		main.beginHmuxPaneRecovery(PANE, "reboot");
		await settle();
		expect(second.says()).toBe("recovering: reboot");
	});

	it("says why a recovery gave up before its beginning was published", async () => {
		const { main, second, settle } = await twoWindows();
		const superseded = main.beginHmuxPaneRecovery(PANE, "reboot");
		await settle();
		superseded.end();
		main.beginHmuxPaneRecovery(PANE, "restore_all").fail("worktree_missing");
		await settle();
		expect(second.says()).toBe("error: worktree_missing");

		// The main window goes on naming it; the pane has moved on.
		second.publishHmuxPaneHealthObservation(PANE, frame("resumed"));
		main.beginHmuxPaneRecovery(OTHER_PANE, "reboot");
		await settle();
		expect(second.says()).toContain("live");
	});

	it("says why a recovery gave up at once after a long quiet", async () => {
		const { main, second, settle } = await twoWindows();
		await vi.advanceTimersByTimeAsync(FRESHNESS_MS * 2);
		main.beginHmuxPaneRecovery(PANE, "restore_all").fail("worktree_missing");
		await settle();
		expect(second.says()).toBe("error: worktree_missing");
	});

	it("doesn't hear an old failure again after the main window stalled", async () => {
		const { main, second, settle, deliver, published } = await twoWindows();
		main.beginHmuxPaneRecovery(PANE, "reboot").fail("refused");
		main.beginHmuxPaneRecovery(OTHER_PANE, "reboot");
		await settle();
		const named = published[published.length - 1];
		second.publishHmuxPaneHealthObservation(PANE, frame("resumed"));
		for (const stop of stops.splice(0, 1)) stop();
		deliver(named);
		await vi.advanceTimersByTimeAsync(FRESHNESS_MS);
		expect(second.says(OTHER_PANE)).toBeUndefined();

		deliver(named);
		expect(second.says(OTHER_PANE)).toBe("recovering: reboot");
		expect(second.says()).toContain("live");
	});

	it("doesn't hear an old failure again from a main window that stayed open", async () => {
		const { main, second, settle } = await twoWindows();
		main.beginHmuxPaneRecovery(PANE, "reboot").fail("refused");
		main.beginHmuxPaneRecovery(OTHER_PANE, "reboot");
		await settle();
		second.publishHmuxPaneHealthObservation(PANE, frame("resumed"));

		// Its close withdrew what it vouched for, then failed.
		window.dispatchEvent(new Event("pagehide"));
		await vi.advanceTimersByTimeAsync(0);
		expect(second.says(OTHER_PANE)).toBeUndefined();
		await vi.advanceTimersByTimeAsync(REPEAT_MS + 400);
		expect(second.says(OTHER_PANE)).toBe("recovering: reboot");
		expect(second.says()).toContain("live");
	});

	it("goes by its own frame while the main window still settles", async () => {
		const { main, second, settle } = await twoWindows();
		const recovery = main.beginHmuxPaneRecovery(PANE, "reboot");
		await settle();
		second.publishHmuxPaneHealthObservation(PANE, frame("successor"));
		expect(second.says()).toContain("live");

		// The main window repeats the recovery it still runs.
		await vi.advanceTimersByTimeAsync(REPEAT_MS + 400);
		expect(second.says()).toContain("live");
		recovery.end();
		await settle();
		expect(second.says()).toContain("live");
	});

	it("follows a recovery already running when its window opens, not one that was settled before", async () => {
		const bus = mainWindowMirrorBus<HmuxPaneRecoveryReport[]>();
		const main = await openWindow();
		stops.push(main.mirror.publish(bus.transport));
		main.beginHmuxPaneRecovery(PANE, "reboot");
		main.beginHmuxPaneRecovery(OTHER_PANE, "reboot").fail("refused");
		await vi.advanceTimersByTimeAsync(COALESCE_MS);

		const second = await openWindow();
		stops.push(second.mirror.follow(bus.transport));
		await vi.advanceTimersByTimeAsync(COALESCE_MS);
		expect(second.says(PANE)).toBe("recovering: reboot");
		expect(second.says(OTHER_PANE)).toBeUndefined();
	});

	it("stops saying it when the main window closes, is destroyed or falls silent", async () => {
		const { main, second, settle, deliver, destroyMain, published } =
			await twoWindows();
		main.beginHmuxPaneRecovery(PANE, "reboot");
		await settle();
		const running = published[published.length - 1];
		expect(second.says()).toBe("recovering: reboot");

		window.dispatchEvent(new Event("pagehide"));
		await vi.advanceTimersByTimeAsync(0);
		expect(second.says()).toBeUndefined();

		for (const state of ["running", "restored"]) {
			deliver(running);
			deliver(running?.map((report) => ({ ...report, state })));
			expect(second.says()).toBe("recovering: reboot");
			destroyMain();
			expect(second.says()).toBeUndefined();
		}

		for (const stop of stops.splice(0, 1)) stop();
		deliver(running);
		await vi.advanceTimersByTimeAsync(FRESHNESS_MS - 1);
		expect(second.says()).toBe("recovering: reboot");
		await vi.advanceTimersByTimeAsync(1);
		expect(second.says()).toBeUndefined();
	});

	it("drops a publication it cannot read whole", async () => {
		const { second, deliver } = await twoWindows();
		const report = {
			paneHealthId: PANE,
			recoveryId: "r1",
			reason: "reboot",
			state: "running",
		};
		for (const payload of [
			null,
			{ 0: report },
			[report, { ...report, recoveryId: "" }],
			[report, { ...report, state: "paused" }],
			[report, { ...report, reason: undefined }],
		]) {
			deliver(payload);
		}
		expect(second.says()).toBeUndefined();
	});
});

describe("the main window", () => {
	it("publishes a burst once, repeats it while a recovery runs, and nothing after", async () => {
		const { main, published, settle } = await twoWindows();
		const quiet = published.length;
		const recoveries = [PANE, OTHER_PANE].map((pane) =>
			main.beginHmuxPaneRecovery(pane, "reboot"),
		);
		await settle();
		expect(published).toHaveLength(quiet + 1);
		await vi.advanceTimersByTimeAsync(REPEAT_MS + 400);
		expect(published).toHaveLength(quiet + 2);

		recoveries[0]?.end();
		recoveries[1]?.fail("refused");
		await settle();
		expect(published[published.length - 1]).toMatchObject([
			{ paneHealthId: OTHER_PANE, reason: "refused", state: "failed" },
		]);
		const settled = published.length;
		await vi.advanceTimersByTimeAsync(REPEAT_MS * 3);
		expect(published).toHaveLength(settled);
	});

	it("publishes nothing for what its own attachments observe", async () => {
		const { main, published, settle } = await twoWindows();
		const before = published.length;
		main.publishHmuxPaneHealthObservation(PANE, frame("epoch"));
		main.publishHmuxPaneHealthObservation(PANE, {
			kind: "connection",
			state: "recovering",
		});
		await settle();
		expect(published).toHaveLength(before);
	});
});
