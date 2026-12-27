import { expect, it, vi } from "vitest";

import { pageWork } from "@/lib/workspace/performance/pageWork";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
	invoke: (...args: unknown[]) => invokeMock(...args),
}));

it("sends manual provider refresh through the shared native snapshot owner", async () => {
	const starts = pageWork.counts["read.usage_recent_snapshot"];
	const replies = pageWork.counts["event.usageRead"];
	const { usageRecent, usageRefresh } = await import("./system");
	const initial = {
		fiveHours: { marker: "old" },
		twentyFourHours: { marker: "old-day" },
	};
	const next = {
		fiveHours: { marker: "new" },
		twentyFourHours: { marker: "new-day" },
	};
	invokeMock.mockResolvedValueOnce(initial).mockResolvedValue(next);
	await expect(usageRecent(5)).resolves.toEqual(initial.fiveHours);
	await expect(usageRefresh("codex")).resolves.toEqual(next);
	expect(invokeMock).toHaveBeenLastCalledWith("usage_recent_snapshot", {
		refresh: "codex",
	});
	await expect(usageRecent(24)).resolves.toEqual(next.twentyFourHours);
	expect(invokeMock).toHaveBeenCalledTimes(2);
	expect(pageWork.counts["read.usage_recent_snapshot"]).toBe(starts + 2);
	expect(pageWork.counts["event.usageRead"]).toBe(replies + 2);
	await usageRefresh("claude");
	expect(invokeMock).toHaveBeenLastCalledWith("usage_recent_snapshot", {
		refresh: "claude",
	});
});
