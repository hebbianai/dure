// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	beginHmuxPaneRecovery,
	clearHmuxPaneHealth,
	getHmuxPaneHealth,
	publishHmuxPaneHealthObservation,
	useHmuxPaneHealthPresentation,
} from "@/lib/terminal/hmuxPaneHealthStore";

const paneHealthId = "desktop-health-store:term:one";

afterEach(() => clearHmuxPaneHealth(paneHealthId));

describe("Hmux pane health store", () => {
	it("advances exact frame high-waters without republishing live chrome", () => {
		let renders = 0;
		const { result } = renderHook(() => {
			renders += 1;
			return useHmuxPaneHealthPresentation(paneHealthId);
		});

		act(() => {
			publishHmuxPaneHealthObservation(
				paneHealthId,
				{
					kind: "frame_received",
					terminalEpoch: "epoch-one",
					sequence: "41",
				},
				10,
			);
		});
		const livePresentation = result.current;
		expect(livePresentation).toMatchObject({
			state: "live",
			terminalEpoch: "epoch-one",
			receivedSequence: undefined,
			presentedSequence: undefined,
		});
		expect(renders).toBe(2);

		act(() => {
			publishHmuxPaneHealthObservation(
				paneHealthId,
				{
					kind: "frame_presented",
					terminalEpoch: "epoch-one",
					sequence: "41",
				},
				11,
			);
			publishHmuxPaneHealthObservation(
				paneHealthId,
				{
					kind: "frame_received",
					terminalEpoch: "epoch-one",
					sequence: "42",
				},
				12,
			);
		});

		expect(result.current).toBe(livePresentation);
		expect(renders).toBe(2);
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "live",
			terminalEpoch: "epoch-one",
			receivedSequence: "42",
			presentedSequence: "41",
			updatedAt: 12,
		});
	});

	it("publishes connection transitions and treats duplicates as no-ops", () => {
		publishHmuxPaneHealthObservation(
			paneHealthId,
			{
				kind: "frame_presented",
				terminalEpoch: "epoch-two",
				sequence: "7",
			},
			20,
		);
		const { result } = renderHook(() =>
			useHmuxPaneHealthPresentation(paneHealthId),
		);

		act(() => {
			publishHmuxPaneHealthObservation(
				paneHealthId,
				{
					kind: "connection",
					state: "recovering",
					reason: "transport_closed",
				},
				21,
			);
		});
		const recovering = getHmuxPaneHealth(paneHealthId);
		expect(result.current).toMatchObject({
			state: "recovering",
			reason: "transport_closed",
			terminalEpoch: "epoch-two",
			receivedSequence: "7",
			presentedSequence: "7",
		});

		act(() => {
			publishHmuxPaneHealthObservation(
				paneHealthId,
				{
					kind: "connection",
					state: "recovering",
					reason: "transport_closed",
				},
				99,
			);
		});

		expect(getHmuxPaneHealth(paneHealthId)).toBe(recovering);
		expect(getHmuxPaneHealth(paneHealthId)?.updatedAt).toBe(21);
	});

	it("clears the exact and projected record together", () => {
		publishHmuxPaneHealthObservation(paneHealthId, {
			kind: "connection",
			state: "connecting",
		});
		const { result } = renderHook(() =>
			useHmuxPaneHealthPresentation(paneHealthId),
		);
		expect(result.current?.state).toBe("connecting");

		act(() => clearHmuxPaneHealth(paneHealthId));

		expect(result.current).toBeUndefined();
		expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
	});
});

describe("a recovery beside the pane's attachment", () => {
	const observe = (
		observation: Parameters<typeof publishHmuxPaneHealthObservation>[1],
	) => publishHmuxPaneHealthObservation(paneHealthId, observation);
	const frame = {
		kind: "frame_presented",
		terminalEpoch: "epoch-three",
		sequence: "9",
	} as const;

	it("shows while it runs and leaves nothing where no terminal is attached", () => {
		const { result } = renderHook(() =>
			useHmuxPaneHealthPresentation(paneHealthId),
		);
		let recovery!: ReturnType<typeof beginHmuxPaneRecovery>;
		act(() => {
			recovery = beginHmuxPaneRecovery(paneHealthId, "reboot");
		});
		expect(result.current).toMatchObject({
			state: "recovering",
			reason: "reboot",
		});
		act(() => recovery.end());
		expect(result.current).toBeUndefined();
		expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
	});

	it("tells a recovery that runs from an attachment that reconnects", () => {
		const { result } = renderHook(() =>
			useHmuxPaneHealthPresentation(paneHealthId),
		);
		// The same words from both: only who says them differs.
		act(() =>
			observe({ kind: "connection", state: "recovering", reason: "reboot" }),
		);
		expect(result.current?.recovery).toBeUndefined();
		let recovery!: ReturnType<typeof beginHmuxPaneRecovery>;
		act(() => {
			recovery = beginHmuxPaneRecovery(paneHealthId, "reboot");
		});
		expect(result.current?.recovery).toBe("running");
		act(() => recovery.end());
		expect(result.current?.state).toBe("recovering");
		expect(result.current?.recovery).toBeUndefined();
		act(() => beginHmuxPaneRecovery(paneHealthId, "reboot").fail("refused"));
		expect(result.current).toMatchObject({
			state: "error",
			recovery: "failed",
		});
	});

	it("gives the pane back to its attachment when it ends", () => {
		observe(frame);
		const attached = getHmuxPaneHealth(paneHealthId);
		const recovery = beginHmuxPaneRecovery(paneHealthId, "reboot");
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("recovering");
		recovery.end();
		expect(getHmuxPaneHealth(paneHealthId)).toBe(attached);
	});

	it("outlasts the old attachment's own retries until it ends", () => {
		const recovery = beginHmuxPaneRecovery(paneHealthId, "reboot");
		observe({ kind: "connection", state: "error", reason: "host gone" });
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "recovering",
			reason: "reboot",
		});
		recovery.end();
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "error",
			reason: "host gone",
		});
	});

	it("is over once a frame arrives, so a late end or failure is not heard", () => {
		const recovery = beginHmuxPaneRecovery(paneHealthId, "reboot");
		observe(frame);
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("live");
		recovery.fail("late");
		recovery.end();
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("live");
	});

	it("keeps a failure until the attachment or the next recovery says more", () => {
		beginHmuxPaneRecovery(paneHealthId, "reboot").fail("stop refused");
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "error",
			reason: "stop refused",
		});
		const retry = beginHmuxPaneRecovery(paneHealthId, "reboot");
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("recovering");
		retry.end();
		expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();

		beginHmuxPaneRecovery(paneHealthId, "reboot").fail("stop refused");
		observe({ kind: "connection", state: "connecting" });
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("connecting");
	});

	it("stands against an attachment that only goes on retrying the lost session", () => {
		observe(frame);
		const recovery = beginHmuxPaneRecovery(paneHealthId, "reboot");
		recovery.fail("folder missing");
		const failed = { state: "error", reason: "folder missing" };
		for (const reason of ["reattach", "connection refused"]) {
			observe({ kind: "connection", state: "recovering", reason });
			expect(getHmuxPaneHealth(paneHealthId)).toMatchObject(failed);
		}
		// The attachment gave up as well: that is newer, and no less true.
		observe({ kind: "connection", state: "error", reason: "reconnect limit" });
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "error",
			reason: "reconnect limit",
		});

		beginHmuxPaneRecovery(paneHealthId, "reboot").fail("folder missing");
		observe(frame);
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("live");
	});

	it("keeps why a session never started, whatever its attachment says of it", () => {
		beginHmuxPaneRecovery(paneHealthId, "first_start").fail("no CLI", {
			sessionNeverStarted: true,
		});
		for (const state of ["connecting", "recovering", "error", "ended"] as const) {
			observe({ kind: "connection", state, reason: "session not found" });
			expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
				state: "error",
				reason: "no CLI",
			});
		}
		observe(frame);
		expect(getHmuxPaneHealth(paneHealthId)?.state).toBe("live");
	});

	it("runs on when the pane's view goes away, and still says how it ended", () => {
		observe(frame);
		const recovery = beginHmuxPaneRecovery(paneHealthId, "restore all");
		clearHmuxPaneHealth(paneHealthId);
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "recovering",
			reason: "restore all",
		});
		recovery.fail("worktree missing");
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "error",
			reason: "worktree missing",
		});
		// What is over goes with the view that showed it.
		clearHmuxPaneHealth(paneHealthId);
		expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
	});

	it("starts no second wait for a session, and none once the first is over", () => {
		vi.useFakeTimers();
		try {
			const recovery = beginHmuxPaneRecovery(paneHealthId, "restore all");
			recovery.restoredElsewhere(1_000);
			recovery.restoredElsewhere(1_000);
			expect(vi.getTimerCount()).toBe(1);
			vi.advanceTimersByTime(1_000);
			expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
			recovery.restoredElsewhere(1_000);
			beginHmuxPaneRecovery(paneHealthId, "unattended");
			recovery.restoredElsewhere(1_000);
			expect(vi.getTimerCount()).toBe(0);
			expect(getHmuxPaneHealth(paneHealthId)?.reason).toBe("unattended");
		} finally {
			vi.useRealTimers();
		}
	});

	it("hears only the pane's latest recovery", () => {
		const first = beginHmuxPaneRecovery(paneHealthId, "unattended");
		const second = beginHmuxPaneRecovery(paneHealthId, "restore all");
		first.fail("superseded");
		first.end();
		expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
			state: "recovering",
			reason: "restore all",
		});
		second.end();
		expect(getHmuxPaneHealth(paneHealthId)).toBeUndefined();
	});
});
