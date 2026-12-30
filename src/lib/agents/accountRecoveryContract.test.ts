import { describe, expect, it } from "vitest";
import {
	formatRecoveryHeldDetail,
	inRecoveryGroup,
	isRecoveryHold,
	parseRecoveryHeldDetail,
	parseRecoveryObservation,
	parseRecoveryPolicy,
	recoveryGroupAllows,
} from "./accountRecoveryContract";

const account = {
	profile: {
		schemaVersion: 1,
		providerId: "codex",
		referenceId: "team",
		credentialGeneration: "generation-1",
	},
	name: "Team",
};
const observation = {
	attemptId: "recovery-1",
	failureItemId: "failure-1",
	target: account,
	stopped: null,
	turnState: "accepted",
	createdAtMs: 100,
};

describe("backend account recovery wire contract", () => {
	it.each([null, "prepared", "accepted", "uncertain", "failed"])(
		"retains the exact %s send outcome",
		(turnState) => {
			const value = { ...observation, turnState };
			expect(parseRecoveryObservation(value)).toEqual(value);
		},
	);
	it.each([
		{ kind: "exhausted" },
		{ kind: "superseded" },
		{ kind: "failed", code: "credential_profile_unavailable" },
	])(
		"preserves a stopped outcome without private runtime details",
		(stopped) => {
			const value = { ...observation, target: null, turnState: null, stopped };
			expect(parseRecoveryObservation(value)).toEqual(value);
		},
	);
	it.each([
		{ turnState: "retrying" },
		{ stopped: { kind: "failed" } },
		{ target: { ...account, credentialPath: "/private/account" } },
		{ runtime: {} },
		{ failureItemId: "" },
		{ createdAtMs: -1 },
	])("rejects malformed or unsupported recovery fields %j", (change) => {
		expect(
			parseRecoveryObservation({ ...observation, ...change }),
		).toBeUndefined();
	});
	it("keeps when the same account continues after its reset", () => {
		const waiting = {
			...observation,
			target: null,
			turnState: null,
			resumeAtMs: 200,
		};
		expect(parseRecoveryObservation(waiting)).toEqual(waiting);
		// A switch has no reset to wait for; a time must be one.
		expect(
			parseRecoveryObservation({ ...observation, resumeAtMs: 200 }),
		).toBeUndefined();
		expect(
			parseRecoveryObservation({ ...waiting, resumeAtMs: -1 }),
		).toBeUndefined();
	});
	it("reads continuing after a reset, absent as off", () => {
		const policy = {
			schemaVersion: 1,
			providerId: "codex",
			revision: 1,
			enabled: false,
			accounts: [],
			activatedAtMs: 100,
			updatedAtMs: 100,
		};
		expect(parseRecoveryPolicy(policy)?.continueAfterReset).toBe(false);
		expect(
			parseRecoveryPolicy({ ...policy, continueAfterReset: true })
				?.continueAfterReset,
		).toBe(true);
		expect(
			parseRecoveryPolicy({ ...policy, continueAfterReset: "yes" }),
		).toBeUndefined();
	});
	it("reads recovery groups, absent as none, so saving keeps them", () => {
		const policy = {
			schemaVersion: 1,
			providerId: "claude",
			revision: 2,
			enabled: true,
			accounts: [],
			activatedAtMs: 100,
			updatedAtMs: 100,
		};
		expect(parseRecoveryPolicy(policy)?.groups).toEqual([]);
		const groups = [{ name: "Both jobs", accounts: ["work", "default"] }];
		expect(parseRecoveryPolicy({ ...policy, groups })?.groups).toEqual(groups);
		for (const invalid of [
			{},
			[{ name: "", accounts: ["work"] }],
			[{ name: "Both jobs", accounts: [7] }],
			[{ name: "Both jobs", accounts: [], extra: true }],
		])
			expect(
				parseRecoveryPolicy({ ...policy, groups: invalid }),
			).toBeUndefined();
	});
	it("rejects a policy with an account from a different provider", () => {
		expect(
			parseRecoveryPolicy({
				schemaVersion: 1,
				providerId: "claude",
				revision: 1,
				enabled: true,
				accounts: [account],
				activatedAtMs: 100,
				updatedAtMs: 100,
			}),
		).toBeUndefined();
	});
	it("enforces recovery groups as a closed boundary, including login aliases (#4643)", () => {
		const groups = [{ name: "Org X", accounts: ["acc-a", "acc-b"] }];
		const profiles = [
			{
				schemaVersion: 1 as const,
				providerId: "claude",
				referenceId: "acc-a",
				credentialGeneration: "gen-a",
			},
			{
				schemaVersion: 1 as const,
				providerId: "claude",
				referenceId: "acc-a-alias",
				credentialGeneration: "gen-a",
			},
			{
				schemaVersion: 1 as const,
				providerId: "claude",
				referenceId: "acc-b",
				credentialGeneration: "gen-b",
			},
			{
				schemaVersion: 1 as const,
				providerId: "claude",
				referenceId: "acc-c",
				credentialGeneration: "gen-c",
			},
		];
		expect(isRecoveryHold("outside_group")).toBe(true);
		expect(inRecoveryGroup(groups, profiles, "acc-a")).toBe(true);
		expect(inRecoveryGroup(groups, profiles, "acc-a-alias")).toBe(true);
		expect(inRecoveryGroup(groups, profiles, "acc-c")).toBe(false);
		expect(inRecoveryGroup(groups, profiles, undefined)).toBe(false);

		expect(recoveryGroupAllows(groups, profiles, "acc-a", "acc-b")).toBe(true);
		expect(recoveryGroupAllows(groups, profiles, "acc-a-alias", "acc-b")).toBe(
			true,
		);
		expect(recoveryGroupAllows(groups, profiles, "acc-a", "acc-c")).toBe(false);
		expect(recoveryGroupAllows(groups, profiles, "acc-a-alias", "acc-c")).toBe(
			false,
		);
		expect(recoveryGroupAllows(groups, profiles, "acc-c", "acc-a")).toBe(false);
		expect(recoveryGroupAllows(groups, profiles, "acc-c", "acc-b")).toBe(false);
		expect(recoveryGroupAllows(groups, profiles, "acc-c", "acc-d")).toBe(true);
		expect(recoveryGroupAllows([], profiles, "acc-a", "acc-c")).toBe(true);

		const withDefault = [{ name: "Home", accounts: ["default", "acc-b"] }];
		expect(inRecoveryGroup(withDefault, profiles, undefined)).toBe(true);
		expect(recoveryGroupAllows(withDefault, profiles, undefined, "acc-b")).toBe(
			true,
		);
		expect(recoveryGroupAllows(withDefault, profiles, undefined, "acc-c")).toBe(
			false,
		);
		expect(recoveryGroupAllows(withDefault, profiles, "acc-c", "acc-b")).toBe(
			false,
		);
	});
	it("parses and formats recovery group held details", () => {
		const parsed = parseRecoveryHeldDetail({
			account: "Account A",
			refused: [
				{
					account: "Account C",
					reason: "Account C isn't in a group with Account A.",
				},
			],
			groupAccounts: [
				{ accountId: "acc-b", account: "Account B", needs: "not_listed" },
				{ accountId: "acc-d", account: "Account D", needs: "signed_out" },
			],
		});
		expect(parsed).toEqual({
			account: "Account A",
			refused: [
				{
					account: "Account C",
					reason: "Account C isn't in a group with Account A.",
				},
			],
			groupAccounts: [
				{ accountId: "acc-b", account: "Account B", needs: "not_listed" },
				{ accountId: "acc-d", account: "Account D", needs: "signed_out" },
			],
		});
		expect(
			formatRecoveryHeldDetail(parsed, {
				groupAccountsPrefix: (accounts) => `Accounts in its group: ${accounts}.`,
				needs: {
					not_listed: "not on the recovery list",
					signed_out: "signed out",
					full: "at its limit",
					same_login: "same login",
					available: "available",
				},
			}),
		).toBe(
			"Account C isn't in a group with Account A. Accounts in its group: Account B (not on the recovery list), Account D (signed out).",
		);
		expect(parseRecoveryHeldDetail({ account: "Account A" })).toBeNull();
		expect(parseRecoveryHeldDetail("bad")).toBeNull();
	});
});

it("keeps the projects that held a recovery move beside the old refusal code", () => {
	expect(
		parseRecoveryHeldDetail({ account: "Work", keptFor: ["notes", "cedar"] }),
	).toEqual({
		account: "Work",
		keptFor: ["notes", "cedar"],
		refused: [],
		groupAccounts: [],
	});
	expect(
		parseRecoveryHeldDetail({ account: "Work", keptFor: [null] }),
	).toBeNull();
});
