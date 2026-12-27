import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	followPreviousBackend,
	parseShownPreviousBackend,
	type ShownPreviousBackend,
} from "./durePreviousBackend";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	heard: undefined as ((event: { payload: unknown }) => void) | undefined,
	unlisten: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async (
		_event: string,
		listener: (event: { payload: unknown }) => void,
	) => {
		mocks.heard = listener;
		return mocks.unlisten;
	},
}));

const payload = (state: string, end: string | null = null) => ({
	appVersion: "0.2.144",
	backend: {
		state,
		release: null,
		processId: 4242,
		startedAtMs: 1_765_670_400_000,
		executable: "/opt/dure/bin/dure-control-plane",
		checks: [
			{ check: "start", ok: false, recorded: "1000", found: "5000" },
			{ check: "later", ok: false },
		],
		process: null,
	},
	end,
	underWay: end !== null,
	startingCurrent: false,
});
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("the older backend the native app shows", () => {
	beforeEach(() => {
		mocks.invoke.mockReset();
		mocks.unlisten.mockReset();
	});

	it("is read whole, without what this app doesn't know", () => {
		expect(parseShownPreviousBackend(payload("unverified"))).toEqual({
			appVersion: "0.2.144",
			backend: {
				state: "unverified",
				release: null,
				processId: 4242,
				startedAtMs: 1_765_670_400_000,
				executable: "/opt/dure/bin/dure-control-plane",
				checks: [
					{ check: "start", ok: false, recorded: "1000", found: "5000" },
				],
				process: null,
				beingEnded: false,
			},
			end: null,
			underWay: false,
			startingCurrent: false,
			updatingData: false,
			start: null,
		});
		expect(
			parseShownPreviousBackend({
				...payload("hung"),
				updatingData: true,
			})?.updatingData,
		).toBe(true);
		for (const start of ["starting", "up", "failed"])
			expect(parseShownPreviousBackend({ ...payload("hung"), start })?.start).toBe(start);
		// One that says nothing of the start, or what this app doesn't know.
		expect(parseShownPreviousBackend({ ...payload("hung"), start: "later" })?.start).toBeNull();
		// A state it doesn't know is not shown as another.
		expect(parseShownPreviousBackend(payload("later"))?.backend).toBeNull();
		expect(parseShownPreviousBackend(null)).toBeUndefined();
		expect(parseShownPreviousBackend({ backend: null })).toBeUndefined();
	});

	it("is what it is now, then each change", async () => {
		mocks.invoke.mockResolvedValue(payload("hung"));
		const heard: ShownPreviousBackend[] = [];
		const stop = followPreviousBackend((shown) => heard.push(shown));
		await settle();
		expect(mocks.invoke).toHaveBeenCalledWith("dure_previous_backend");
		mocks.heard?.({ payload: payload("hung", "asking") });
		expect(heard.map(({ end }) => end)).toEqual([null, "asking"]);
		stop();
		expect(mocks.unlisten).toHaveBeenCalledOnce();
	});

	it("never goes back to an answer older than a change", async () => {
		let answer: (value: unknown) => void = () => {};
		mocks.invoke.mockReturnValue(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		const heard: ShownPreviousBackend[] = [];
		followPreviousBackend((shown) => heard.push(shown));
		await settle();
		mocks.heard?.({ payload: payload("hung", "ending") });
		answer(payload("hung"));
		await settle();
		expect(heard.map(({ end }) => end)).toEqual(["ending"]);
	});

	it("shows nothing in a window the command is refused to", async () => {
		mocks.invoke.mockRejectedValue("full_window_required");
		const onShown = vi.fn();
		followPreviousBackend(onShown);
		await settle();
		expect(onShown).not.toHaveBeenCalled();
	});
});
