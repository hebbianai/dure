import { describe, expect, it } from "vitest";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import {
	collectExpiringSignIns,
	type ExpiringSignInEntry,
	nextSignInExpiryTriggerMs,
	readSeenSignInExpiries,
	recordSeenSignInExpiries,
	SIGN_IN_EXPIRY_NOTICE_BUNDLE_MS,
	SIGN_IN_EXPIRY_NOTICE_TRIGGER_MS,
	selectSignInExpiryNotice,
	signInExpiryTargetServer,
	writeSeenSignInExpiries,
} from "./signInExpiryNotice";

const DAY_MS = 24 * 60 * 60 * 1000;
const NOW = Date.UTC(2026, 11, 28, 12, 0, 0);

function entry(
	id: string,
	daysFromNow: number,
	overrides: Partial<ExpiringSignInEntry> = {},
): ExpiringSignInEntry {
	return {
		key: `local\0claude\0gen-${id}`,
		backendProfileId: "local",
		provider: "claude",
		accountName: id,
		loginExpiresAtMs: NOW + daysFromNow * DAY_MS,
		...overrides,
	};
}

describe("selectSignInExpiryNotice", () => {
	it("waits until at least one unseen login is within 3 days", () => {
		const entries = [entry("work", 4), entry("personal", 6)];
		expect(selectSignInExpiryNotice(entries, {}, NOW)).toBeNull();
		expect(nextSignInExpiryTriggerMs(entries, {}, NOW)).toBe(
			NOW + 4 * DAY_MS - SIGN_IN_EXPIRY_NOTICE_TRIGGER_MS,
		);
	});

	it("bundles every unseen login ending within 7 days into one notice once one is within 3 days", () => {
		const entries = [
			entry("far", 10),
			entry("mid", 5),
			entry("soon", 2),
			entry("later", 7),
		];
		const bundle = selectSignInExpiryNotice(entries, {}, NOW);
		expect(bundle).not.toBeNull();
		expect(bundle?.primary.accountName).toBe("soon");
		expect(bundle?.entries.map((item) => item.accountName)).toEqual([
			"soon",
			"mid",
			"later",
		]);
		expect(SIGN_IN_EXPIRY_NOTICE_BUNDLE_MS).toBe(7 * DAY_MS);
	});

	it("does not announce again for the same sign-in once seen, including logins bundled ahead of time", () => {
		const entries = [entry("work", 2), entry("personal", 5)];
		const bundle = selectSignInExpiryNotice(entries, {}, NOW);
		expect(bundle?.entries).toHaveLength(2);

		const seen = recordSeenSignInExpiries({}, bundle!.entries, NOW);
		expect(selectSignInExpiryNotice(entries, seen, NOW)).toBeNull();
		// Three days later, personal is now 2 days from expiry, still the same sign-in.
		expect(selectSignInExpiryNotice(entries, seen, NOW + 3 * DAY_MS)).toBeNull();
	});

	it("announces again after the user signs in again with a new expiry date", () => {
		const initial = entry("work", 2);
		const seen = recordSeenSignInExpiries({}, [initial], NOW);
		// Re-signed in: new expiry is 30 days later; when time advances to 2 days before it, announce again.
		const renewedAt = NOW + 30 * DAY_MS;
		const renewed: ExpiringSignInEntry = {
			...initial,
			loginExpiresAtMs: renewedAt,
		};
		const laterNow = renewedAt - 2 * DAY_MS;
		const nextBundle = selectSignInExpiryNotice([renewed], seen, laterNow);
		expect(nextBundle?.entries.map((item) => item.accountName)).toEqual(["work"]);
	});

	it("announces a newly-entering unseen login without repeating an already-seen one", () => {
		const work = entry("work", 2);
		const seen = recordSeenSignInExpiries({}, [work], NOW);
		const spare = entry("spare", 2.5);
		const bundle = selectSignInExpiryNotice([work, spare], seen, NOW);
		expect(bundle?.entries.map((item) => item.accountName)).toEqual(["spare"]);
	});
});

describe("collectExpiringSignIns", () => {
	it("collects signed-in expiring logins from backend registries and skips signed-out or far-away ones", () => {
		const snapshot: BackendLoginRegistry = {
			profiles: [
				{
					schemaVersion: 1,
					providerId: "claude",
					referenceId: "claude-work",
					credentialGeneration: "gen-work",
				},
				{
					schemaVersion: 1,
					providerId: "claude",
					referenceId: "claude-out",
					credentialGeneration: "gen-out",
				},
				{
					schemaVersion: 1,
					providerId: "claude",
					referenceId: "claude-fresh",
					credentialGeneration: "gen-fresh",
				},
			],
			policy: {
				schemaVersion: 1,
				providerId: "claude",
				revision: 1,
				enabled: false,
				accounts: [],
				continueAfterReset: false,
				groups: [],
				activatedAtMs: null,
				updatedAtMs: 0,
			},
			names: new Map([
				["gen-work", "work"],
				["gen-out", "out"],
				["gen-fresh", "fresh"],
			]),
			logins: new Map([
				["gen-work", { signedIn: true, loginExpiresAtMs: NOW + 2 * DAY_MS, usage: null }],
				["gen-out", { signedIn: false, loginExpiresAtMs: NOW + DAY_MS, usage: null }],
				["gen-fresh", { signedIn: true, loginExpiresAtMs: NOW + 14 * DAY_MS, usage: null }],
			]),
		};

		const collected = collectExpiringSignIns(
			[
				{
					backendProfileId: "build-box",
					serverName: "build-box",
					provider: "claude",
					snapshot,
				},
			],
			NOW,
		);
		expect(collected).toEqual([
			{
				key: "build-box\0claude\0gen-work",
				backendProfileId: "build-box",
				serverName: "build-box",
				provider: "claude",
				accountName: "work",
				loginExpiresAtMs: NOW + 2 * DAY_MS,
			},
		]);
	});
});

describe("seen storage round-trip and pruning", () => {
	it("persists seen expiries and prunes entries expired over a day ago", () => {
		const bag = new Map<string, string>();
		const storage = {
			getItem: (key: string) => bag.get(key) ?? null,
			setItem: (key: string, value: string) => {
				bag.set(key, value);
			},
		};
		const pruned = recordSeenSignInExpiries(
			{
				"local\0claude\0old": NOW - 2 * DAY_MS,
				"local\0claude\0keep": NOW + DAY_MS,
			},
			[entry("work", 2)],
			NOW,
		);
		writeSeenSignInExpiries(pruned, storage);
		expect(readSeenSignInExpiries(storage)).toEqual({
			"local\0claude\0keep": NOW + DAY_MS,
			"local\0claude\0gen-work": NOW + 2 * DAY_MS,
		});
	});
});

describe("signInExpiryTargetServer", () => {
	it("opens that computer when every named login is on one server, else local", () => {
		const remoteOne = entry("ci-1", 1, { backendProfileId: "box-1", serverName: "Build Box" });
		const remoteTwo = entry("ci-2", 4, { backendProfileId: "box-1", serverName: "Build Box" });
		const localOne = entry("work", 2);
		expect(signInExpiryTargetServer([remoteOne, remoteTwo])).toBe("box-1");
		expect(signInExpiryTargetServer([remoteOne, localOne])).toBe("local");
		expect(signInExpiryTargetServer([localOne])).toBe("local");
	});
});
