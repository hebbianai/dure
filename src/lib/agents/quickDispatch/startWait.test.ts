// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { startDownload, useStartDownloads, watchStartDownload } from "./startWait";

const MB = 1024 ** 2;
const waiting = (fields: object) => ({ schemaVersion: 1, receipt: {}, waitingFor: { kind: "claude_chat_runtime", ...fields } });

describe("startDownload", () => {
	it("reads what has arrived, and the size where the backend knows it", () => {
		expect(startDownload(waiting({ receivedBytes: 0, totalBytes: 300 * MB }))).toEqual({ receivedBytes: 0, totalBytes: 300 * MB });
		expect(startDownload(waiting({ receivedBytes: 5 }))).toEqual({ receivedBytes: 5 });
	});

	it("leaves out a size that can't be right", () => {
		for (const totalBytes of [4, 0, -1, 1.5, 2 ** 40, "300"]) {
			expect(startDownload(waiting({ receivedBytes: 5, totalBytes }))).toEqual({ receivedBytes: 5 });
		}
	});

	it("is null for no wait, a wait it doesn't know and numbers it can't show", () => {
		for (const status of [
			null,
			{ schemaVersion: 1, receipt: {} },
			{ waitingFor: null },
			{ waitingFor: { kind: "something_newer", receivedBytes: 5 } },
			waiting({}),
			waiting({ receivedBytes: -1 }),
			waiting({ receivedBytes: 0.5 }),
			waiting({ receivedBytes: 2 ** 40 }),
		]) {
			expect(startDownload(status)).toBeNull();
		}
	});
});

describe("watchStartDownload", () => {
	const authority = {} as DureBackendRouteAuthorityV1;
	const shown = () => renderHook(() => useStartDownloads()).result;
	const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
	beforeEach(() => {
		vi.useFakeTimers();
	});
	afterEach(() => {
		vi.useRealTimers();
	});

	it("asks from the tenth second, follows the numbers, and forgets them at the end", async () => {
		const ask = vi.fn(async (): Promise<unknown> => waiting({ receivedBytes: 5 * MB }));
		const downloads = shown();
		const end = watchStartDownload("qd_1", authority, ask);

		await pass(9_999);
		expect(ask).not.toHaveBeenCalled();
		await pass(1);
		expect(ask).toHaveBeenCalledWith("qd_1", authority);
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 5 * MB });

		// A download that starts over counts from 0 again.
		ask.mockResolvedValue(waiting({ receivedBytes: 0 }));
		await pass(3_000);
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 0 });

		ask.mockResolvedValue({ schemaVersion: 1, receipt: {} });
		await pass(3_000);
		expect(downloads.current.has("qd_1")).toBe(false);

		ask.mockResolvedValue(waiting({ receivedBytes: 5 }));
		await pass(3_000);
		act(end);
		expect(downloads.current.size).toBe(0);
		const asked = ask.mock.calls.length;
		await pass(60_000);
		expect(ask).toHaveBeenCalledTimes(asked);
	});

	it("keeps no number after an answer that fails, and asks again", async () => {
		const ask = vi.fn(async (): Promise<unknown> => waiting({ receivedBytes: 5 }));
		const downloads = shown();
		const end = watchStartDownload("qd_1", authority, ask);
		await pass(10_000);
		ask.mockRejectedValueOnce(new Error("busy"));
		await pass(3_000);
		expect(downloads.current.has("qd_1")).toBe(false);
		await pass(3_000);
		expect(downloads.current.has("qd_1")).toBe(true);
		act(end);
	});

	it("asks a backend that can't tell only once", async () => {
		const ask = vi.fn(async (): Promise<unknown> => {
			throw new DureBackendRequestError("backend_transport_capability_missing", "missing", { kind: "transport" }, {
				capability: "agent_spawn.wait_observation.v1",
			});
		});
		const end = watchStartDownload("qd_1", authority, ask);
		await pass(60_000);
		expect(ask).toHaveBeenCalledTimes(1);
		end();
	});

	it("takes no answer that comes after its end", async () => {
		let answer!: (status: unknown) => void;
		const downloads = shown();
		const end = watchStartDownload("qd_1", authority, () => new Promise((resolve) => { answer = resolve; }));
		await pass(10_000);
		end();
		await act(async () => answer(waiting({ receivedBytes: 5 })));
		expect(downloads.current.size).toBe(0);
	});
});
