import { afterEach, describe, expect, it, vi } from "vitest";
import {
	collectWindowSamples,
	type WindowSampleCollectorBackend,
} from "./windowSampleCollection";

interface Sample {
	windowLabel: string;
	value: number;
}

interface Request {
	requestId: string;
	replyWindowLabel: string;
	kind: "sample";
}

function parseResponse(value: unknown) {
	const response = value as { requestId?: unknown; sample?: Partial<Sample> };
	return typeof response?.requestId === "string" &&
		typeof response.sample?.windowLabel === "string" &&
		typeof response.sample.value === "number"
		? { requestId: response.requestId, sample: response.sample as Sample }
		: undefined;
}

describe("window sample collection", () => {
	it("collects the current WebView first and live peers in lexical order", async () => {
		let respond: (payload: unknown) => void = () => undefined;
		const stop = vi.fn();
		const backend: WindowSampleCollectorBackend<Sample, Request> = {
			currentWindowLabel: () => "main",
			listWindowLabels: async () => ["win-b", "main", "win-a", "win-b"],
			readLocal: () => ({ windowLabel: "main", value: 0 }),
			listenResponse: async (listener) => {
				respond = listener;
				return stop;
			},
			emitRequest: async (windowLabel, request) => {
				respond({
					requestId: request.requestId,
					sample: { windowLabel, value: windowLabel === "win-a" ? 1 : 2 },
				});
			},
		};

		const result = await collectWindowSamples(
			backend,
			parseResponse,
			20,
			(requestId, replyWindowLabel) => ({
				requestId,
				replyWindowLabel,
				kind: "sample",
			}),
		);

		expect(result.expectedWindowLabels).toEqual(["main", "win-a", "win-b"]);
		expect([...result.samples.values()]).toEqual([
			{ windowLabel: "main", value: 0 },
			{ windowLabel: "win-a", value: 1 },
			{ windowLabel: "win-b", value: 2 },
		]);
		expect(stop).toHaveBeenCalledOnce();
	});

	it("returns the available samples when a live peer does not respond", async () => {
		const backend: WindowSampleCollectorBackend<Sample, Request> = {
			currentWindowLabel: () => "main",
			listWindowLabels: async () => ["main", "stalled"],
			readLocal: () => ({ windowLabel: "main", value: 0 }),
			listenResponse: async () => () => undefined,
			emitRequest: async () => undefined,
		};

		const result = await collectWindowSamples(
			backend,
			parseResponse,
			1,
			(requestId, replyWindowLabel) => ({
				requestId,
				replyWindowLabel,
				kind: "sample",
			}),
		);

		expect([...result.samples.keys()]).toEqual(["main"]);
	});

	describe("a long wait", () => {
		afterEach(() => {
			vi.useRealTimers();
		});
		const ask = (requestId: string, replyWindowLabel: string): Request => ({
			requestId,
			replyWindowLabel,
			kind: "sample",
		});
		/** One other window; `answer` decides what each request to it does. */
		function loading(
			windows: string[],
			answer: (respond: (value: number) => void, nth: number) => void = () =>
				undefined,
		) {
			let respond: (payload: unknown) => void = () => undefined;
			const asked: string[] = [];
			const backend: WindowSampleCollectorBackend<Sample, Request> = {
				currentWindowLabel: () => "main",
				listWindowLabels: async () => [...windows],
				readLocal: () => ({ windowLabel: "main", value: 0 }),
				listenResponse: async (listener) => {
					respond = listener;
					return () => {
						respond = () => undefined;
					};
				},
				emitRequest: async (windowLabel, request) => {
					asked.push(windowLabel);
					answer(
						(value) =>
							respond({
								requestId: request.requestId,
								sample: { windowLabel, value },
							}),
						asked.length,
					);
				},
			};
			return { backend, asked };
		}

		it("asks a silent window again, which hears it once its page listens", async () => {
			vi.useFakeTimers();
			const { backend, asked } = loading(
				["main", "win-new"],
				(respond, nth) => {
					if (nth >= 3) respond(nth);
				},
			);
			const collecting = collectWindowSamples(
				backend,
				parseResponse,
				30_000,
				ask,
			);
			await vi.advanceTimersByTimeAsync(2_100);
			const result = await collecting;
			expect(asked).toEqual(["win-new", "win-new", "win-new"]);
			expect(result.samples.get("win-new")).toEqual({
				windowLabel: "win-new",
				value: 3,
			});
			expect(vi.getTimerCount()).toBe(0);
		});

		it("takes an answer that comes seconds after its request", async () => {
			vi.useFakeTimers();
			const { backend } = loading(["main", "win-busy"], (respond, nth) => {
				if (nth === 1) setTimeout(() => respond(1), 4_500);
			});
			const collecting = collectWindowSamples(
				backend,
				parseResponse,
				30_000,
				ask,
			);
			await vi.advanceTimersByTimeAsync(4_600);
			const result = await collecting;
			expect(result.samples.get("win-busy")?.value).toBe(1);
		});

		it("ends at once when a silent window is gone, and leaves it absent", async () => {
			vi.useFakeTimers();
			const windows = ["main", "win-closing"];
			const { backend, asked } = loading(windows);
			const collecting = collectWindowSamples(
				backend,
				parseResponse,
				30_000,
				ask,
			);
			await vi.advanceTimersByTimeAsync(1_500);
			windows.pop();
			await vi.advanceTimersByTimeAsync(600);
			const result = await collecting;
			expect(result.expectedWindowLabels).toEqual(["main", "win-closing"]);
			expect([...result.samples.keys()]).toEqual(["main"]);
			expect(asked).toHaveLength(2);
			expect(vi.getTimerCount()).toBe(0);
		});

		it("asks once when the wait is a second or less", async () => {
			vi.useFakeTimers();
			const { backend, asked } = loading(["main", "win-silent"]);
			const collecting = collectWindowSamples(
				backend,
				parseResponse,
				1_000,
				ask,
			);
			await vi.advanceTimersByTimeAsync(1_000);
			await collecting;
			expect(asked).toHaveLength(1);
			expect(vi.getTimerCount()).toBe(0);
		});
	});
});
