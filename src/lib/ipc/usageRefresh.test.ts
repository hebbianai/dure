import { afterEach, expect, it, vi } from "vitest";

import { setUsageLogStateReader, usageRecent, usageRefresh, usageStats } from "./system";
import { useStore } from "@/store";
import { pageWork } from "@/lib/workspace/performance/pageWork";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
	invoke: (...args: unknown[]) => invokeMock(...args),
}));

afterEach(() => {
	setUsageLogStateReader(undefined);
	invokeMock.mockReset();
});

it("sends manual provider refresh through the shared native snapshot owner", async () => {
	setUsageLogStateReader(useStore.getState);
	useStore.getState().setInstalledAgents(["claude", "codex"]);
	useStore.getState().setUiPrefs({ usageScanProviders: ["claude"] });
	const starts = pageWork.counts["read.usage_recent_snapshot"];
	const replies = pageWork.counts["event.usageRead"];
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
	expect(invokeMock).toHaveBeenCalledWith("usage_recent_snapshot", {
		refresh: undefined, sources: { claude: true, codex: false },
	});
	await expect(usageRefresh("codex")).resolves.toEqual(next);
	expect(invokeMock).toHaveBeenLastCalledWith("usage_recent_snapshot", {
		refresh: "codex",
		sources: { claude: true, codex: false },
	});
	await expect(usageRecent(24)).resolves.toEqual(next.twentyFourHours);
	expect(invokeMock).toHaveBeenCalledTimes(2);
	expect(pageWork.counts["read.usage_recent_snapshot"]).toBe(starts + 2);
	expect(pageWork.counts["event.usageRead"]).toBe(replies + 2);
	await usageRefresh("claude");
	expect(invokeMock).toHaveBeenLastCalledWith("usage_recent_snapshot", {
		refresh: "claude",
		sources: { claude: true, codex: false },
	});
	useStore.getState().setUiPrefs({ usageScanProviders: [] });
	await usageRecent(5);
	expect(invokeMock).toHaveBeenLastCalledWith("usage_recent_snapshot", {
		refresh: undefined, sources: { claude: false, codex: false },
	});
	useStore.getState().setUiPrefs({ usageScanProviders: undefined });
});

it("sends just the selected logs to the historical reader", async () => {
	const report = { claude: { total: 0 }, codex: { total: 100 } };
	invokeMock.mockResolvedValueOnce(report);
	await expect(usageStats(7, ["codex"])).resolves.toBe(report);
	expect(invokeMock).toHaveBeenLastCalledWith("usage_stats", {
		days: 7, sources: { claude: false, codex: true },
	});
});

it("opens no logs before the desktop supplies its preferences", async () => {
	useStore.getState().setInstalledAgents(["claude", "codex"]);
	invokeMock.mockResolvedValue({ fiveHours: {}, twentyFourHours: {} });
	await usageRecent(5);
	expect(invokeMock).toHaveBeenLastCalledWith("usage_recent_snapshot", {
		refresh: undefined, sources: { claude: false, codex: false },
	});
});
