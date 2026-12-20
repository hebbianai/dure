import { describe, expect, it } from "vitest";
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
		expect(usageProviders([])).toEqual(["claude", "codex"]);
		expect(usageProviders([account("kimi"), account("antigravity")])).toEqual([
			"claude",
			"codex",
			"antigravity",
		]);
	});
});
