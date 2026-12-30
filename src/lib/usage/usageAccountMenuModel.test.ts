import { describe, expect, it } from "vitest";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import type { AccountLoginIdentity } from "@/lib/ipc";
import {
	buildUsageAccountMenu,
	collectUsageAccountCandidates,
} from "@/lib/usage/usageAccountMenuModel";
import type { AccountProfile } from "@/types";

const SYSTEM = "System login";

function account(
	id: string,
	name: string,
	dir = `/accounts/claude-${name}`,
): AccountProfile {
	return { id, provider: "claude", name, dir };
}

function profile(referenceId: string, credentialGeneration: string) {
	return {
		schemaVersion: 1 as const,
		providerId: "claude",
		referenceId,
		credentialGeneration,
	};
}

function auth(
	email: string | null,
	plan: string | null = null,
): AccountLoginIdentity {
	return { status: "authenticated", email, plan };
}

function unknown(email: string | null = null): AccountLoginIdentity {
	return { status: "unknown", email, plan: null };
}

function signedOut(email: string | null = null): AccountLoginIdentity {
	return { status: "unauthenticated", email, plan: null };
}

describe("usageAccountMenuModel", () => {
	it("does not merge logins by matching email, name, or plan when positive identity evidence is unavailable", () => {
		const accounts = [
			account("acc-work", "work"),
			account("acc-personal", "personal"),
		];
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("alex@example.com", "Max")],
			[accounts[0].dir, auth("alex@example.com", "Max")],
			[accounts[1].dir, auth("alex@example.com", "Max")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: "acc-work",
			systemLabel: SYSTEM,
		});

		expect(model.selectable).toHaveLength(3);
		expect(model.alternateSources).toHaveLength(0);
		expect(model.signedOut).toHaveLength(0);
		expect(
			model.selectable.map((row) => ({
				id: row.id,
				label: row.label,
				secondary: row.secondary,
				selected: row.selected,
			})),
		).toEqual([
			{
				id: undefined,
				label: "alex@example.com",
				secondary: SYSTEM,
				selected: false,
			},
			{
				id: "acc-work",
				label: "alex@example.com",
				secondary: "work",
				selected: true,
			},
			{
				id: "acc-personal",
				label: "alex@example.com",
				secondary: "personal",
				selected: false,
			},
		]);
		expect(model.activeTrigger).toEqual({
			label: "alex@example.com",
			secondary: "work",
		});
	});

	it("keeps two different workspaces with a shared display email separate and distinguished", () => {
		const accounts = [
			account("acc-work", "work"),
			account("acc-personal", "personal"),
		];
		const registry: BackendLoginRegistry = {
			policy: null,
			profiles: [
				profile("acc-work", "gen-work"),
				profile("acc-personal", "gen-personal"),
			],
			defaultProviderIdentity: "user-1:ws-work",
			logins: new Map([
				[
					"gen-work",
					{
						signedIn: true,
						usage: null,
						providerIdentity: "user-1:ws-work",
					},
				],
				[
					"gen-personal",
					{
						signedIn: true,
						usage: null,
						providerIdentity: "user-1:ws-personal",
					},
				],
			]),
		};
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("alex@example.com")],
			[accounts[0].dir, auth("alex@example.com")],
			[accounts[1].dir, auth("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
			registry,
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: "acc-work",
			systemLabel: SYSTEM,
		});

		// System login and acc-work share confirmed providerIdentity (user-1:ws-work):
		// one row retains the selected profile, while System login stays reachable as an alternate source.
		// acc-personal has a different workspace (user-1:ws-personal): separate row.
		expect(
			model.selectable.map((row) => ({
				id: row.id,
				label: row.label,
				secondary: row.secondary,
				selected: row.selected,
			})),
		).toEqual([
			{
				id: "acc-work",
				label: "alex@example.com",
				secondary: "work",
				selected: true,
			},
			{
				id: "acc-personal",
				label: "alex@example.com",
				secondary: "personal",
				selected: false,
			},
		]);
		expect(
			model.alternateSources.map((row) => ({
				id: row.id,
				label: row.label,
				secondary: row.secondary,
			})),
		).toEqual([
			{
				id: undefined,
				label: "alex@example.com",
				secondary: SYSTEM,
			},
		]);
	});

	it("retains System login as the primary row when selected in a confirmed group and exposes the saved profile as alternate", () => {
		const accounts = [account("acc-work", "work")];
		const registry: BackendLoginRegistry = {
			policy: null,
			profiles: [profile("acc-work", "gen-work")],
			defaultProviderIdentity: "user-1:ws-work",
			logins: new Map([
				[
					"gen-work",
					{
						signedIn: true,
						usage: null,
						providerIdentity: "user-1:ws-work",
					},
				],
			]),
		};
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("alex@example.com")],
			[accounts[0].dir, auth("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
			registry,
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: undefined,
			systemLabel: SYSTEM,
		});

		expect(model.hasChoices).toBe(true);
		expect(model.selectable).toHaveLength(1);
		expect(model.selectable[0]).toMatchObject({
			id: undefined,
			isSystem: true,
			label: "alex@example.com",
			secondary: SYSTEM,
			selected: true,
		});
		expect(model.alternateSources).toHaveLength(1);
		expect(model.alternateSources[0]).toMatchObject({
			id: "acc-work",
			isSystem: false,
			label: "alex@example.com",
			secondary: "work",
		});
		expect(model.activeTrigger).toEqual({
			label: "alex@example.com",
			secondary: SYSTEM,
		});
	});

	it("collapses an active alias sharing the same profile folder or credential generation while keeping it selected", () => {
		const accounts = [
			account("acc-work", "work", "/accounts/claude-work"),
			account("claude-work", "work-cli", "/accounts/claude-work"),
			account("acc-other", "other", "/accounts/claude-other"),
		];
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("system@example.com")],
			["/accounts/claude-work", auth("work@example.com")],
			["/accounts/claude-other", auth("other@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: "claude-work",
			systemLabel: SYSTEM,
		});

		expect(model.selectable.map((row) => row.id)).toEqual([
			undefined,
			"claude-work",
			"acc-other",
		]);
		expect(model.selectable[1]).toMatchObject({
			id: "claude-work",
			name: "work-cli",
			label: "work@example.com",
			selected: true,
		});
		// Same profile folder is not a distinct launch source.
		expect(model.alternateSources).toHaveLength(0);
		expect(model.radioValue).toBe("credential:claude-work");
	});

	it("keeps unknown status selectable and puts confirmed signed-out entries at the end", () => {
		const accounts = [
			account("acc-expired", "expired"),
			account("acc-unknown", "sandbox"),
			account("acc-active", "work"),
		];
		const identities = new Map<string | undefined, AccountLoginIdentity | null>([
			[undefined, unknown()],
			[accounts[0].dir, signedOut("alex@example.com")],
			[accounts[1].dir, unknown("alex@example.com")],
			[accounts[2].dir, auth("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: "acc-active",
			systemLabel: SYSTEM,
		});

		expect(model.selectable.map((row) => row.id)).toEqual([
			undefined,
			"acc-unknown",
			"acc-active",
		]);
		expect(model.signedOut.map((row) => row.id)).toEqual(["acc-expired"]);
		expect(model.signedOut[0]).toMatchObject({
			id: "acc-expired",
			label: "alex@example.com",
			secondary: "expired",
			confirmedSignedOut: true,
		});
		// Unknown status stays in selectable and is never treated as signed out.
		expect(model.selectable[1]).toMatchObject({
			id: "acc-unknown",
			label: "alex@example.com",
			secondary: "sandbox",
			confirmedSignedOut: false,
		});
	});

	it("never merges a confirmed signed-out entry even if registry holds a stale providerIdentity", () => {
		const accounts = [account("acc-expired", "expired")];
		const registry: BackendLoginRegistry = {
			policy: null,
			profiles: [profile("acc-expired", "gen-expired")],
			defaultProviderIdentity: "user-1:ws-work",
			logins: new Map([
				[
					"gen-expired",
					{
						signedIn: false,
						usage: null,
						providerIdentity: "user-1:ws-work",
					},
				],
			]),
		};
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("alex@example.com")],
			[accounts[0].dir, signedOut("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
			registry,
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: undefined,
			systemLabel: SYSTEM,
		});

		expect(model.selectable.map((row) => row.id)).toEqual([undefined]);
		expect(model.signedOut.map((row) => row.id)).toEqual(["acc-expired"]);
		expect(model.alternateSources).toHaveLength(0);
	});

	it("omits secondary when primary labels are distinct and unmerged", () => {
		const accounts = [
			account("acc-a", "claude-a"),
			account("acc-b", "claude-b"),
		];
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth(null)],
			[accounts[0].dir, auth("a@example.com")],
			[accounts[1].dir, auth("b@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: "acc-a",
			systemLabel: SYSTEM,
		});

		expect(model.selectable.map((row) => row.secondary)).toEqual([
			undefined,
			undefined,
			undefined,
		]);
		expect(model.activeTrigger).toEqual({ label: "a@example.com" });
	});

	it("falls back to folder or short ID when two colliding rows also share the same profile name", () => {
		const accounts = [
			account("acc-long-alpha-1234", "shared", "/accounts/claude-ws-a"),
			account("acc-long-beta-5678", "shared", "/accounts/claude-ws-b"),
		];
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth(null)],
			[accounts[0].dir, auth("alex@example.com")],
			[accounts[1].dir, auth("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: accounts[0].id,
			systemLabel: SYSTEM,
		});

		expect(model.selectable[1]?.secondary).toBe("shared · claude-ws-a");
		expect(model.selectable[2]?.secondary).toBe("shared · claude-ws-b");
	});

	it("keeps full distinct IDs when shortened ID prefixes and folder basenames collide", () => {
		const accounts = [
			account("acc-shared12345-alpha", "shared", "/root-a/claude-shared"),
			account("acc-shared12345-beta", "shared", "/root-b/claude-shared"),
		];
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth(null)],
			[accounts[0].dir, auth("alex@example.com")],
			[accounts[1].dir, auth("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: accounts[0].id,
			systemLabel: SYSTEM,
		});

		expect(model.selectable[1]?.secondary).toBe("shared · acc-shared12345-alpha");
		expect(model.selectable[2]?.secondary).toBe("shared · acc-shared12345-beta");
	});

	it("keeps two distinct paths sharing the same folder basename separate even with an ambiguous registry referenceId or contradictory generations", () => {
		const accounts = [
			account("acc-root-a", "work-a", "/root-a/claude-work"),
			account("acc-root-b", "work-b", "/root-b/claude-work"),
		];
		const registry: BackendLoginRegistry = {
			policy: null,
			profiles: [
				profile("claude-work", "gen-ambiguous"),
				profile("acc-root-a", "gen-a"),
				profile("acc-root-b", "gen-b"),
			],
			logins: new Map([
				["gen-ambiguous", { signedIn: true, usage: null, providerIdentity: "user-1:ws-ambig" }],
				["gen-a", { signedIn: true, usage: null, providerIdentity: "user-1:ws-a" }],
				["gen-b", { signedIn: true, usage: null, providerIdentity: "user-1:ws-b" }],
			]),
		};
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth(null)],
			[accounts[0].dir, auth("alex@example.com")],
			[accounts[1].dir, auth("alex@example.com")],
		]);
		const candidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
			registry,
			registryReadAtMs: 1_000,
		});

		const model = buildUsageAccountMenu({
			candidates,
			activeId: "acc-root-a",
			systemLabel: SYSTEM,
		});
		expect(model.selectable.map((row) => row.id)).toEqual([undefined, "acc-root-a", "acc-root-b"]);
		expect(model.alternateSources).toHaveLength(0);

		// When only the ambiguous folder referenceId exists, neither path borrows its identity.
		const ambiguousOnly: BackendLoginRegistry = {
			policy: null,
			profiles: [profile("claude-work", "gen-ambiguous")],
			defaultProviderIdentity: "user-1:ws-ambig",
			logins: new Map([
				["gen-ambiguous", { signedIn: true, usage: null, providerIdentity: "user-1:ws-ambig" }],
			]),
		};
		const ambiguousCandidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
			registry: ambiguousOnly,
			registryReadAtMs: 1_000,
		});
		expect(ambiguousCandidates[1]?.credentialGeneration).toBeUndefined();
		expect(ambiguousCandidates[1]?.providerIdentity).toBeUndefined();
		expect(ambiguousCandidates[2]?.credentialGeneration).toBeUndefined();
		expect(ambiguousCandidates[2]?.providerIdentity).toBeUndefined();
		const ambiguousModel = buildUsageAccountMenu({
			candidates: ambiguousCandidates,
			activeId: "acc-root-a",
			systemLabel: SYSTEM,
		});
		expect(ambiguousModel.selectable.map((row) => row.id)).toEqual([
			undefined,
			"acc-root-a",
			"acc-root-b",
		]);
	});

	it("does not collapse a login that just signed in using stale cached registry evidence or conflicting live emails", () => {
		const accounts = [account("acc-work", "work", "/accounts/claude-work")];
		const registry: BackendLoginRegistry = {
			policy: null,
			profiles: [profile("acc-work", "gen-work")],
			defaultProviderIdentity: "user-1:ws-work",
			logins: new Map([
				["gen-work", { signedIn: true, usage: null, providerIdentity: "user-1:ws-work" }],
			]),
		};
		const identities = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("alex@example.com")],
			[accounts[0].dir, auth("alex@example.com")],
		]);

		// acc-work just signed in at t=2000, after the registry snapshot at t=1000.
		const freshSignInCandidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => identities.get(dir),
			signedInAtFor: (dir) => (dir === accounts[0].dir ? 2_000 : undefined),
			registry,
			registryReadAtMs: 1_000,
		});
		const freshSignInModel = buildUsageAccountMenu({
			candidates: freshSignInCandidates,
			activeId: "acc-work",
			systemLabel: SYSTEM,
		});
		expect(freshSignInModel.selectable.map((row) => row.id)).toEqual([undefined, "acc-work"]);
		expect(freshSignInModel.alternateSources).toHaveLength(0);

		// Even without a sign-in timestamp, conflicting confirmed live emails refuse to collapse.
		const conflictingEmails = new Map<string | undefined, AccountLoginIdentity>([
			[undefined, auth("alex@example.com")],
			[accounts[0].dir, auth("other@example.com")],
		]);
		const conflictingCandidates = collectUsageAccountCandidates({
			provider: "claude",
			accounts,
			systemLabel: SYSTEM,
			identityFor: (dir) => conflictingEmails.get(dir),
			registry,
			registryReadAtMs: 1_000,
		});
		const conflictingModel = buildUsageAccountMenu({
			candidates: conflictingCandidates,
			activeId: "acc-work",
			systemLabel: SYSTEM,
		});
		expect(conflictingModel.selectable.map((row) => row.id)).toEqual([undefined, "acc-work"]);
		expect(conflictingModel.alternateSources).toHaveLength(0);
	});
});
