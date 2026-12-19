// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { t } from "@/lib/i18n";
import { startDetail, startDownload, useStartDownloads, watchStartDownload } from "./startWait";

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

describe("startDetail", () => {
	it("says the download, what may be downloaded, or nothing once it was", () => {
		const start = { intentId: "qd_1", host: null, worktree: false, mayDownloadClaude: true };
		const says = (download?: { receivedBytes: number } | null) => startDetail(start, download);
		expect(says({ receivedBytes: 0 })).toBe(t("agents.quickDispatch.progress.downloadingClaude"));
		expect(says()).toBe(t("agents.quickDispatch.progress.firstClaudeChat"));
		expect(says(null)).toBeNull();
		expect(startDetail({ ...start, mayDownloadClaude: false }, undefined)).toBeNull();
	});
});

describe("watchStartDownload", () => {
	const here = { target: { source: "local" } } as DureBackendRouteAuthorityV1;
	const there = { target: { source: "ssh" } } as DureBackendRouteAuthorityV1;
	const shown = () => renderHook(() => useStartDownloads()).result;
	const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
	const answering = (fields: object) => vi.fn(async (): Promise<unknown> => waiting(fields));
	beforeEach(() => {
		vi.useFakeTimers();
	});
	afterEach(() => {
		vi.useRealTimers();
	});

	it("asks before the tenth second, follows the numbers, and forgets them at the end", async () => {
		const ask = answering({ receivedBytes: 5 * MB });
		const downloads = shown();
		const end = watchStartDownload("qd_1", () => here, ask);

		await pass(7_999);
		expect(ask).not.toHaveBeenCalled();
		await pass(1);
		expect(ask).toHaveBeenCalledWith("qd_1", here);
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 5 * MB });

		// A download that starts over counts from 0 again.
		ask.mockResolvedValue(waiting({ receivedBytes: 0 }));
		await pass(3_000);
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 0 });

		act(end);
		expect(downloads.current.size).toBe(0);
		const asked = ask.mock.calls.length;
		await pass(60_000);
		expect(ask).toHaveBeenCalledTimes(asked);
	});

	it("says of a start that has downloaded that it has, and nothing of one that never did", async () => {
		const ask = vi.fn(async (): Promise<unknown> => ({ schemaVersion: 1, receipt: {} }));
		const downloads = shown();
		const end = watchStartDownload("qd_1", () => here, ask);
		await pass(8_000);
		expect(downloads.current.has("qd_1")).toBe(false);

		ask.mockResolvedValueOnce(waiting({ receivedBytes: 5 }));
		await pass(6_000);
		expect(downloads.current.get("qd_1")).toBeNull();
		act(end);
	});

	it("keeps no number after an answer that fails or is late, and asks again", async () => {
		const ask = answering({ receivedBytes: 5 });
		const downloads = shown();
		const end = watchStartDownload("qd_1", () => here, ask);
		await pass(8_000);
		ask.mockRejectedValueOnce(new Error("busy"));
		await pass(3_000);
		expect(downloads.current.get("qd_1")).toBeNull();

		let answer!: (status: unknown) => void;
		ask.mockResolvedValueOnce(waiting({ receivedBytes: 6 }));
		ask.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
		await pass(3_000);
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 6 });
		await pass(3_000 + 9_999);
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 6 });
		await pass(1);
		expect(downloads.current.get("qd_1")).toBeNull();
		await act(async () => answer(waiting({ receivedBytes: 7 })));
		expect(downloads.current.get("qd_1")).toEqual({ receivedBytes: 7 });
		act(end);
	});

	it("asks a server less often, since each question is a login, and follows the start to another backend", async () => {
		const asked: DureBackendRouteAuthorityV1[] = [];
		const ask = async (_intentId: string, authority: DureBackendRouteAuthorityV1) => {
			asked.push(authority);
			return waiting({ receivedBytes: 5 });
		};
		let route = there;
		const end = watchStartDownload("qd_1", () => route, ask);
		await pass(8_000 + 14_999);
		expect(asked).toEqual([there]);
		route = here;
		await pass(1 + 3_000);
		expect(asked).toEqual([there, here, here]);
		act(end);
	});

	it("asks a backend that can't tell only once", async () => {
		const ask = vi.fn(async (): Promise<unknown> => {
			throw new DureBackendRequestError("backend_transport_capability_missing", "missing", { kind: "transport" }, {
				capability: "agent_spawn.wait_observation.v1",
			});
		});
		const downloads = shown();
		const end = watchStartDownload("qd_1", () => here, ask);
		await pass(60_000);
		expect(ask).toHaveBeenCalledTimes(1);
		expect(downloads.current.has("qd_1")).toBe(false);
		end();
	});

	it("takes no answer that comes after its end", async () => {
		let answer!: (status: unknown) => void;
		const downloads = shown();
		const end = watchStartDownload("qd_1", () => here, () => new Promise((resolve) => { answer = resolve; }));
		await pass(8_000);
		end();
		await act(async () => answer(waiting({ receivedBytes: 5 })));
		expect(downloads.current.size).toBe(0);
	});
});
