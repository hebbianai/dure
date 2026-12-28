import { afterEach, expect, it, vi } from "vitest";

import { usageRecent, usageRefresh, usageStats } from "./system";
import { useStore } from "@/store";
import { pageWork } from "@/lib/workspace/performance/pageWork";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
	invoke: (...args: unknown[]) => invokeMock(...args),
}));

afterEach(() => {
	invokeMock.mockReset();
});

it("sends manual provider refresh through the shared native snapshot owner", async () => {
	useStore.setState({ installedAgents: [], installedAgentsDetected: false });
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
		refresh: undefined,
	});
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
	// Neither detection nor a statistics exclusion invalidates the recent windows.
	useStore.getState().setInstalledAgents(["codex"]);
	useStore.getState().setUiPrefs({ usageScanProviders: [] });
	await expect(usageRecent(5)).resolves.toEqual(next.fiveHours);
	expect(invokeMock).toHaveBeenCalledTimes(3);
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
