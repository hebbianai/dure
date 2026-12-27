import { describe, expect, it } from "vitest";
import type { UsageRecentReport } from "@/lib/ipc";
import { servedLogin } from "@/test/loginUsageFixture";
import type { AccountProfile } from "@/types";
import { accountUsageProfiles, usageProviders } from "./accountUsageProfiles";

describe("accountUsageProfiles", () => {
	it("includes each checked provider's default and registered profiles", () => {
		const accounts: AccountProfile[] = [
			{ id: "cx", name: "Codex", provider: "codex", dir: "/profiles/cx" },
			{ id: "cl", name: "Claude", provider: "claude", dir: "/profiles/cl" },
			{ id: "gm", name: "Gemini", provider: "gemini", dir: "/profiles/gm" },
			{ id: "ag", name: "Work", provider: "antigravity", dir: "/profiles/ag" },
		];
		expect(accountUsageProfiles(accounts)).toEqual([
			{ providerId: "codex", credentialId: null, directory: null },
			{ providerId: "codex", credentialId: "cx", directory: "/profiles/cx" },
			{ providerId: "claude", credentialId: null, directory: null },
			{ providerId: "claude", credentialId: "cl", directory: "/profiles/cl" },
			// Never the person's own agy login: only Dure's accounts.
			{ providerId: "antigravity", credentialId: "ag", directory: "/profiles/ag" },
			{ providerId: "grok", credentialId: null, directory: null },
		]);
	});
});

describe("usageProviders", () => {
	const account = (provider: AccountProfile["provider"]): AccountProfile => ({
		id: `acc-${provider}`,
		name: "Work",
		provider,
		dir: `/profiles/${provider}`,
	});

	it("lists a provider once Dure can read the use of a login of it", () => {
		// Claude's and Codex's default logins are read without any account.
		expect(usageProviders([], null)).toEqual(["claude", "codex"]);
		expect(usageProviders([account("kimi"), account("antigravity")], null)).toEqual([
			"claude",
			"codex",
			"antigravity",
		]);
	});

	it("lists Grok Build only while the report holds a reading of its plan", () => {
		const report = (login: Parameters<typeof servedLogin>[1]) =>
			({ grokLogins: [servedLogin(null, login)] }) as unknown as UsageRecentReport;
		const failed = { checkedAt: 100, error: "grok_usage_timeout" };
		expect(
			usageProviders([], report({ capturedAt: null, lastCheck: failed })),
		).toEqual(["claude", "codex"]);
		expect(
			usageProviders([], report({ capturedAt: 50, lastCheck: failed })),
		).toContain("grok");
	});
});
