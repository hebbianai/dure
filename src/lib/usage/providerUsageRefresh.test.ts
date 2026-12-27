import { afterEach, describe, expect, it, vi } from "vitest";
import type { AccountProfile } from "@/types";

const mocks = vi.hoisted(() => ({
	accountUsageProfilesSync: vi.fn(),
	usageRefresh: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
	accountUsageProfilesSync: mocks.accountUsageProfilesSync,
	usageRefresh: mocks.usageRefresh,
}));

import {
	refreshProviderUsage,
	subscribeProviderUsageRefresh,
} from "@/lib/usage/providerUsageRefresh";

afterEach(() => {
	vi.clearAllMocks();
});

describe("refreshProviderUsage", () => {
	it("syncs the account catalog, refreshes the provider, and notifies subscribers", async () => {
		const fiveHours = { marker: "5h" };
		const twentyFourHours = { marker: "24h" };
		mocks.accountUsageProfilesSync.mockResolvedValue(undefined);
		mocks.usageRefresh.mockResolvedValue({ fiveHours, twentyFourHours });
		const received: unknown[] = [];
		const unsubscribe = subscribeProviderUsageRefresh((snapshot) => {
			received.push(snapshot);
		});
		const accounts: AccountProfile[] = [
			{
				id: "acc-agy",
				provider: "antigravity",
				name: "work",
				dir: "/tmp/antigravity-work",
			},
		];

		try {
			await refreshProviderUsage("antigravity", accounts);
		} finally {
			unsubscribe();
		}

		expect(mocks.accountUsageProfilesSync).toHaveBeenCalledWith([
			{ providerId: "codex", credentialId: null, directory: null },
			{ providerId: "claude", credentialId: null, directory: null },
			{
				providerId: "antigravity",
				credentialId: "acc-agy",
				directory: "/tmp/antigravity-work",
			},
			{ providerId: "grok", credentialId: null, directory: null },
		]);
		expect(mocks.usageRefresh).toHaveBeenCalledWith("antigravity");
		expect(received).toEqual([{ fiveHours, twentyFourHours }]);
	});
});
