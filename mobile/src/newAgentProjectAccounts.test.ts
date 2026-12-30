import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { NewDraft, NewOffer } from "./newAgent";
import {
	accountSheetNotes,
	filterOfferAccounts,
	projectAccountsStartBlock,
	reconcileDraftAccount,
} from "./newAgentProjectAccounts";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

const OFFER: NewOffer = {
	schemaVersion: 1,
	projects: [
		{ projectId: "proj-a", name: "Client Portal", pathHint: "/work/a" },
		{ projectId: "proj-b", name: "Internal Tools", pathHint: "/work/b" },
	],
	agents: [],
	providers: [{ providerId: "claude", label: "claude" }],
	accounts: [
		{ label: "Provider default", executionProfile: { kind: "provider_default" } },
		{
			label: "Signed Out",
			executionProfile: { kind: "credential_reference", reference_id: "acct-out" },
			availability: "signed_out",
		},
		{
			label: "Full",
			executionProfile: { kind: "credential_reference", reference_id: "acct-full" },
			availability: "limit_reached",
		},
		{
			label: "Work",
			executionProfile: { kind: "credential_reference", reference_id: "acct-work" },
			availability: "unknown",
		},
		{
			label: "Personal",
			executionProfile: { kind: "credential_reference", reference_id: "acct-personal" },
			availability: "unknown",
		},
	],
	models: [],
	efforts: [],
	permissions: ["require_approvals"],
	defaults: { providerId: "claude" },
	truncated: false,
};

const draft = (overrides: Partial<NewDraft> = {}): NewDraft => ({
	hubId: "mac",
	note: "Ship it",
	place: { kind: "project", projectId: "proj-a" },
	providerId: "claude",
	...overrides,
});

afterEach(() => {
	saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
});

describe("newAgentProjectAccounts (#4643)", () => {
	it("changes nothing for an older computer without projectAccounts", () => {
		const filtered = filterOfferAccounts(OFFER, { kind: "project", projectId: "proj-a" });
		expect(filtered.state.kind).toBe("unrestricted");
		expect(filtered.inheritedAllowed).toBe(true);
		expect(filtered.accounts).toEqual(OFFER.accounts);
		expect(reconcileDraftAccount(draft(), OFFER)).toBeUndefined();
		expect(
			projectAccountsStartBlock(draft(), OFFER, "claude", "Studio", "Client Portal"),
		).toBeUndefined();
	});

	it("never hides an account on unknown or malformed projectAccounts values", () => {
		for (const bad of [
			"future-shape",
			42,
			["acct-work"],
			{ futureFlag: true },
			{ allowed: "not-an-array" },
			{ unreadable: "yes" },
		]) {
			const weirdOffer: NewOffer = {
				...OFFER,
				projectAccounts: {
					"proj-a": bad as unknown as { allowed?: string[]; unreadable?: boolean },
				},
			};
			const filtered = filterOfferAccounts(weirdOffer, { kind: "project", projectId: "proj-a" });
			expect(filtered.state.kind).toBe("unrestricted");
			expect(filtered.inheritedAllowed).toBe(true);
			expect(filtered.accounts).toEqual(OFFER.accounts);
		}
	});

	it("keeps Inherited only when its account is in the set, else picks the first signed-in allowed account with room", () => {
		const withDefault: NewOffer = {
			...OFFER,
			projectAccounts: {
				"proj-a": { allowed: ["default", "acct-work"] },
			},
		};
		const kept = filterOfferAccounts(withDefault, { kind: "project", projectId: "proj-a" });
		expect(kept.inheritedAllowed).toBe(true);
		expect(kept.accounts.map((a) => a.label)).toEqual(["Provider default", "Work"]);
		expect(reconcileDraftAccount(draft(), withDefault)).toBeUndefined();

		const withoutDefault: NewOffer = {
			...OFFER,
			projectAccounts: {
				"proj-a": { allowed: ["acct-out", "acct-full", "acct-work"] },
			},
		};
		const filtered = filterOfferAccounts(withoutDefault, { kind: "project", projectId: "proj-a" });
		expect(filtered.inheritedAllowed).toBe(false);
		expect(filtered.accounts.map((a) => a.label)).toEqual(["Signed Out", "Full", "Work"]);
		// Skips signed_out and limit_reached to choose Work, remembering Dure picked it.
		expect(reconcileDraftAccount(draft(), withoutDefault)).toEqual({
			executionProfile: { kind: "credential_reference", reference_id: "acct-work" },
			autoAccount: true,
		});
		// Changing to another project whose set excludes Personal also moves to Work (auto-picked).
		expect(
			reconcileDraftAccount(
				draft({ executionProfile: { kind: "credential_reference", reference_id: "acct-personal" } }),
				withoutDefault,
			),
		).toEqual({
			executionProfile: { kind: "credential_reference", reference_id: "acct-work" },
			autoAccount: true,
		});
	});

	it("returns an auto-picked account to Inherited on unrestricted places while keeping an account the person chose", () => {
		const restricted: NewOffer = {
			...OFFER,
			projectAccounts: {
				"proj-a": { allowed: ["acct-work"] },
			},
		};
		const autoPicked = draft({
			place: { kind: "project", projectId: "proj-b" },
			executionProfile: { kind: "credential_reference", reference_id: "acct-work" },
			autoAccount: true,
		});
		// Moving to an unrestricted project, No project, or a folder returns to Inherited.
		expect(reconcileDraftAccount(autoPicked, restricted)).toEqual({
			executionProfile: undefined,
			autoAccount: undefined,
		});
		expect(
			reconcileDraftAccount({ ...autoPicked, place: { kind: "no_project" } }, restricted),
		).toEqual({
			executionProfile: undefined,
			autoAccount: undefined,
		});
		expect(
			reconcileDraftAccount({ ...autoPicked, place: { kind: "folder", path: "/tmp/work" } }, restricted),
		).toEqual({
			executionProfile: undefined,
			autoAccount: undefined,
		});

		// An account the person explicitly chose (no autoAccount) stays on unrestricted places.
		const personPicked = draft({
			place: { kind: "project", projectId: "proj-b" },
			executionProfile: { kind: "credential_reference", reference_id: "acct-work" },
		});
		expect(reconcileDraftAccount(personPicked, restricted)).toBeUndefined();
		expect(
			reconcileDraftAccount({ ...personPicked, place: { kind: "no_project" } }, restricted),
		).toBeUndefined();
		expect(
			reconcileDraftAccount({ ...personPicked, place: { kind: "folder", path: "/tmp/work" } }, restricted),
		).toBeUndefined();
	});

	it("returns exact EN and KO block sentences for empty and unreadable project sets", () => {
		const emptyOffer: NewOffer = {
			...OFFER,
			projectAccounts: { "proj-a": { allowed: [] } },
		};
		const unreadableOffer: NewOffer = {
			...OFFER,
			projectAccounts: { "proj-a": { unreadable: true } },
		};

		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
		expect(
			projectAccountsStartBlock(draft(), emptyOffer, "claude", "Mac Studio", "Client Portal"),
		).toBe(
			"Client Portal has no account for Claude Code. Choose one in Dure on Mac Studio, under Settings → Agents.",
		);
		expect(
			projectAccountsStartBlock(draft(), unreadableOffer, "claude", "Mac Studio", "Client Portal"),
		).toBe(
			"Dure on Mac Studio can't read Client Portal's accounts, so no agent can start there. Choose them again on that computer, under Settings → Agents.",
		);

		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
		expect(
			projectAccountsStartBlock(draft(), emptyOffer, "claude", "Mac Studio", "Client Portal"),
		).toBe(
			"Client Portal 프로젝트에 Claude Code 계정이 없습니다. Mac Studio의 Dure에서 설정 → 에이전트로 가서 고르세요.",
		);
		expect(
			projectAccountsStartBlock(draft(), unreadableOffer, "claude", "Mac Studio", "Client Portal"),
		).toBe(
			"Mac Studio의 Dure가 Client Portal 프로젝트의 계정 목록을 읽지 못해 에이전트를 시작할 수 없습니다. 그 컴퓨터의 설정 → 에이전트에서 다시 고르세요.",
		);
	});
});

describe("accounts kept for other projects (#3734)", () => {
	const place = { kind: "no_project" } as const;
	const withEntry = (
		entry: NonNullable<NewOffer["projectAccounts"]>[string],
		key = "proj-a",
	): NewOffer => ({ ...OFFER, projectAccounts: { [key]: entry } });
	const notes = (offer: NewOffer, input = draft(), project = "cedar") =>
		accountSheetNotes(input, offer, "claude", "Studio", project);
	const block = (offer: NewOffer, input = draft(), project = "cedar") =>
		projectAccountsStartBlock(input, offer, "claude", "Studio", project);
	const kept = [
		{ accountId: "acct-work", keptFor: ["notes"] },
		{ accountId: "acct-personal", keptFor: ["notes", "birch"] },
	];

	beforeEach(() => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
	});

	it("gives each kept account its line, and the project's own line only with a set", () => {
		const lines = ["Work is kept for notes.", "Personal is kept for notes, birch."];
		const entry = { allowed: ["default"], keptAccounts: kept };
		expect(notes(withEntry({ ...entry, restricted: false }))).toEqual(lines);
		expect(notes(withEntry(entry))).toEqual(["cedar uses only these accounts.", ...lines]);
		// Without a project, nothing says "No project uses only these accounts."
		const nowhere = withEntry({ ...entry, restricted: false }, "");
		expect(notes(nowhere, draft({ place }), "No project")).toEqual(lines);
		expect(filterOfferAccounts(nowhere, place).accounts.map((a) => a.label)).toEqual([
			"Provider default",
		]);
	});

	it("says nothing about a keep whose projects the computer can't name", () => {
		const entry = {
			allowed: ["default"],
			restricted: false,
			keptAccounts: [{ accountId: "acct-work", keptFor: [] }],
		};
		expect(notes(withEntry(entry))).toEqual([]);
		expect(block(withEntry({ ...entry, allowed: [] }))).toBe(
			"cedar has no account for Claude Code. Choose one in Dure on Studio, under Settings → Agents.",
		);
	});

	it("puts the keeps before what to do when Start is blocked", () => {
		const entry = {
			allowed: [],
			restricted: false,
			keptAccounts: [{ accountId: "default", keptFor: ["notes"] }, kept[0]],
		};
		expect(block(withEntry(entry))).toBe(
			"The default account is kept for notes. Work is kept for notes. cedar has no account for Claude Code. Choose one in Dure on Studio, under Settings → Agents.",
		);
		expect(block(withEntry(entry, ""), draft({ place }), "No project")).toBe(
			"The default account is kept for notes. Work is kept for notes. There is no account for Claude Code here. Choose one in Dure on Studio, under Settings → Agents.",
		);
	});

	it("doesn't call No project by a name when the accounts can't be read", () => {
		expect(block(withEntry({ unreadable: true }, ""), draft({ place }), "No project")).toBe(
			"Dure on Studio can't read which accounts may be used, so no agent can start here. Check them on that computer, under Settings → Agents.",
		);
	});
});
