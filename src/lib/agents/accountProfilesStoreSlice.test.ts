import { describe, expect, it } from "vitest";
import { ProviderCredentialUnsupportedError } from "@/lib/agents/providerCredentials";
import { createAccountProfilesStoreSlice } from "./accountProfilesStoreSlice";

/** Minimal host harness — applies updater patches the way zustand's set does. */
function harness() {
	const slice = createAccountProfilesStoreSlice(
		(updater) => {
			const next = updater(host.state);
			if (next === host.state) return;
			host.state = { ...host.state, ...next };
		},
		() => host.state,
	);
	const host = {
		state: slice,
	};
	return host;
}

describe("accountProfilesStoreSlice", () => {
	it("계정 프로필 미지원 provider의 등록·활성화는 던진다", () => {
		const host = harness();
		expect(() =>
			host.state.addAccount({ provider: "gemini", name: "x", dir: "/d" }),
		).toThrow(ProviderCredentialUnsupportedError);
		expect(() => host.state.setActiveAccount("gemini", "acc-1")).toThrow(
			ProviderCredentialUnsupportedError,
		);
		expect(host.state.accounts).toEqual([]);
	});

	it("removeAccount는 그 계정을 가리키던 활성 지정을 함께 거둔다", () => {
		const host = harness();
		const acc = host.state.addAccount({
			provider: "claude",
			name: "work",
			dir: "/d",
		});
		host.state.setActiveAccount("claude", acc.id);
		expect(host.state.activeAccounts.claude).toBe(acc.id);
		host.state.removeAccount(acc.id);
		expect(host.state.accounts).toEqual([]);
		expect("claude" in host.state.activeAccounts).toBe(false);
	});

	it("keeps one entry per login directory", () => {
		const host = harness();
		const first = host.state.addAccount({
			provider: "claude",
			name: "work",
			dir: "/root/accounts/claude-work",
		});
		const again = host.state.addAccount({
			provider: "claude",
			name: "Work",
			dir: "/root/accounts/claude-work",
		});
		// The legacy root reaches the same folder under another path.
		const legacy = host.state.addAccount({
			provider: "claude",
			name: "work",
			dir: "/legacy-root/accounts/claude-work/",
		});
		expect(again).toBe(first);
		expect(legacy).toBe(first);
		expect(host.state.accounts).toEqual([first]);
		// Another provider's folder of that name is another login.
		host.state.addAccount({
			provider: "codex",
			name: "work",
			dir: "/root/accounts/claude-work",
		});
		expect(host.state.accounts).toHaveLength(2);
	});

	it("adds the registry's logins the list lacks, once", () => {
		const host = harness();
		const registry = {
			providerId: "claude" as const,
			profiles: [
				{
					schemaVersion: 1 as const,
					providerId: "claude",
					referenceId: "claude-cli",
					credentialGeneration: "generation-cli",
				},
			],
			policy: null,
			accountsRoot: "/root/accounts",
		};
		host.state.addRegisteredLogins(registry);
		const listed = host.state.accounts;
		expect(listed).toEqual([
			{
				id: "claude-cli",
				provider: "claude",
				name: "cli",
				dir: "/root/accounts/claude-cli",
			},
		]);
		host.state.addRegisteredLogins(registry);
		// Nothing new leaves the list itself untouched.
		expect(host.state.accounts).toBe(listed);
		// Adding the same directory in the app returns the listed login.
		expect(
			host.state.addAccount({
				provider: "claude",
				name: "cli",
				dir: "/root/accounts/claude-cli",
			}).id,
		).toBe("claude-cli");
		expect(host.state.accounts).toHaveLength(1);
	});
});
