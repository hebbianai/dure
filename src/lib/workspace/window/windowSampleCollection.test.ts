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
		/** The other windows; `answer` decides what each request to one does. */
		function loading(
			windows: string[],
			answer: (
				respond: (value: number) => void,
				nth: number,
				windowLabel: string,
			) => void = () => undefined,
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
						windowLabel,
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

		it("no longer expects a silent window that was closed", async () => {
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
			// The next look, not the 28 seconds that were left.
			await vi.advanceTimersByTimeAsync(600);
			const result = await collecting;
			expect(result.expectedWindowLabels).toEqual(["main"]);
			expect([...result.samples.keys()]).toEqual(["main"]);
			expect(asked).toHaveLength(2);
			expect(vi.getTimerCount()).toBe(0);
		});

		it("goes on waiting for the other windows after one was closed", async () => {
			vi.useFakeTimers();
			const windows = ["main", "win-busy", "win-closing"];
			let answering = false;
			const { backend } = loading(windows, (respond, _nth, windowLabel) => {
				if (windowLabel !== "win-busy" || answering) return;
				answering = true;
				setTimeout(() => respond(7), 3_000);
			});
			const collecting = collectWindowSamples(
				backend,
				parseResponse,
				30_000,
				ask,
			);
			await vi.advanceTimersByTimeAsync(1_500);
			windows.pop();
			await vi.advanceTimersByTimeAsync(1_600);
			const result = await collecting;
			expect(result.expectedWindowLabels).toEqual(["main", "win-busy"]);
			expect(result.samples.get("win-busy")?.value).toBe(7);
			expect(vi.getTimerCount()).toBe(0);
		});

		it("keeps waiting for a window when asking it again fails", async () => {
			vi.useFakeTimers();
			const { backend } = loading(["main", "win-busy"], (respond, nth) => {
				if (nth === 1) setTimeout(() => respond(1), 2_500);
			});
			const first = backend.emitRequest;
			let sent = 0;
			const collecting = collectWindowSamples(
				{
					...backend,
					emitRequest: (windowLabel, request) => {
						sent += 1;
						return sent === 1
							? first(windowLabel, request)
							: Promise.reject(new Error("not sent"));
					},
				},
				parseResponse,
				30_000,
				ask,
			);
			await vi.advanceTimersByTimeAsync(2_600);
			const result = await collecting;
			expect(sent).toBe(3);
			expect(result.samples.get("win-busy")?.value).toBe(1);
		});

		it("sends nothing after the wait has ended, also when a look at the windows ends late", async () => {
			vi.useFakeTimers();
			const { backend, asked } = loading(["main", "win-silent"]);
			let looks = 0;
			const collecting = collectWindowSamples(
				{
					...backend,
					// The look at one second takes half a second; the wait ends first.
					listWindowLabels: () => {
						looks += 1;
						return looks === 1
							? backend.listWindowLabels()
							: new Promise((resolve) =>
									setTimeout(() => resolve(["main", "win-silent"]), 500),
								);
					},
				},
				parseResponse,
				1_300,
				ask,
			);
			await vi.advanceTimersByTimeAsync(1_300);
			await collecting;
			await vi.advanceTimersByTimeAsync(1_000);
			expect(looks).toBe(2);
			expect(asked).toHaveLength(1);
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
