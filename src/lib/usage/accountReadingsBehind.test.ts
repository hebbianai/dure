import { expect, it, vi } from "vitest";

const checkBehindMock = vi.fn();
const usageRefreshMock = vi.fn();
vi.mock("@/lib/ipc", () => ({
	accountUsageCheckBehind: (provider: string) => checkBehindMock(provider),
	usageRefresh: (provider: string) => usageRefreshMock(provider),
}));

import { accountReadingsBehind, refreshWhenBehind } from "./accountReadingsBehind";

it("is behind only when the app says so", async () => {
	checkBehindMock.mockResolvedValueOnce(true);
	await expect(accountReadingsBehind("claude")).resolves.toBe(true);
	expect(checkBehindMock).toHaveBeenLastCalledWith("claude");
	checkBehindMock.mockResolvedValueOnce(false);
	await expect(accountReadingsBehind("codex")).resolves.toBe(false);
	// A window or build without the command, or a failed call, says nothing.
	checkBehindMock.mockResolvedValueOnce(null);
	await expect(accountReadingsBehind("claude")).resolves.toBe(false);
	checkBehindMock.mockRejectedValueOnce(new Error("unknown command"));
	await expect(accountReadingsBehind("claude")).resolves.toBe(false);
});

it("refreshes only a checked provider whose readings are behind", async () => {
	const fresh = { marker: "fresh" };
	usageRefreshMock.mockResolvedValue({ fiveHours: fresh, twentyFourHours: {} });
	checkBehindMock.mockResolvedValueOnce(true);
	await expect(refreshWhenBehind("claude")).resolves.toBe(fresh);
	expect(usageRefreshMock).toHaveBeenLastCalledWith("claude");
	checkBehindMock.mockResolvedValueOnce(false);
	await expect(refreshWhenBehind("codex")).resolves.toBeNull();
	// A provider the check does not read is never asked about.
	checkBehindMock.mockClear();
	await expect(refreshWhenBehind("gemini")).resolves.toBeNull();
	expect(checkBehindMock).not.toHaveBeenCalled();
	expect(usageRefreshMock).toHaveBeenCalledTimes(1);
});
