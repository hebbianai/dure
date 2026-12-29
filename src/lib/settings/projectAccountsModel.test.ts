import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	accountEntryKey,
	buildSavedProjectAccounts,
	DEFAULT_ACCOUNT_ID,
	formatOutsideAgentsList,
	initialSelectedProjectAccountKeys,
	removedEntryKey,
	resolveProjectAccountsRowState,
	type SelectableProjectAccount,
	summarizeProjectAccounts,
} from "@/lib/settings/projectAccountsModel";

const AVAILABLE: readonly SelectableProjectAccount[] = [
	{
		providerId: "claude",
		accountId: "work",
		label: "Work",
		providerIdentity: "claude-u1:org-1",
	},
	{
		providerId: "claude",
		accountId: "personal",
		label: "Personal",
		providerIdentity: "claude-u2:org-2",
		status: { kind: "signed_out", text: "signed out" },
	},
	{
		providerId: "codex",
		accountId: DEFAULT_ACCOUNT_ID,
		label: "System default",
		providerIdentity: "codex-u1:ws-1",
	},
];

describe("projectAccountsModel", () => {
	it("groups saved entries by provider and marks signed-out and removed entries", () => {
		const groups = summarizeProjectAccounts(
			[
				{ providerId: "claude", accountId: "work" },
				{ providerId: "claude", accountId: "personal" },
				{ providerId: "claude", accountId: "old-acct" },
				{ providerId: "codex", accountId: DEFAULT_ACCOUNT_ID },
			],
			AVAILABLE,
		);

		expect(groups).toEqual([
			{
				providerId: "claude",
				providerLabel: "Claude Code",
				items: [
					{
						key: "claude\0work\0",
						label: "Work",
						warn: undefined,
					},
					{
						key: "claude\0personal\0",
						label: "Personal",
						warn: "signed_out",
					},
					{
						key: "claude\0old-acct\0",
						label: "old-acct",
						warn: "removed",
					},
				],
			},
			{
				providerId: "codex",
				providerLabel: "Codex",
				items: [
					{
						key: `codex\0${DEFAULT_ACCOUNT_ID}\0`,
						label: "System default",
						warn: undefined,
					},
				],
			},
		]);
	});

	it("names up to 4 outside agents in full and collapses 5+ with remaining count", () => {
		const make = (n: number) => ({
			agentId: `a${n}`,
			displayName: `Agent ${n}`,
			providerId: "claude",
			accountId: "personal",
		});
		const labelOf = (_p: string, a: string) =>
			a === "personal" ? "Personal" : a;

		expect(formatOutsideAgentsList([make(1)], labelOf)).toBe(
			"Agent 1 (Personal)",
		);
		expect(formatOutsideAgentsList([make(1), make(2), make(3)], labelOf)).toBe(
			"Agent 1 (Personal), Agent 2 (Personal), Agent 3 (Personal)",
		);
		// With only 1 more agent (4 total), name it rather than "and 1 more".
		expect(
			formatOutsideAgentsList(
				[make(1), make(2), make(3), make(4)],
				labelOf,
			),
		).toBe(
			"Agent 1 (Personal), Agent 2 (Personal), Agent 3 (Personal), Agent 4 (Personal)",
		);
		expect(
			formatOutsideAgentsList(
				[make(1), make(2), make(3), make(4), make(5)],
				labelOf,
			),
		).toBe(
			t("settings.projectAccounts.outsideAgentsMore", {
				agents: "Agent 1 (Personal), Agent 2 (Personal), Agent 3 (Personal)",
				count: 2,
			}),
		);
	});

	it("preserves providerIdentity from available accounts or existing saved entries", () => {
		const removed = {
			providerId: "claude",
			accountId: "removed-still-checked",
			providerIdentity: "old-identity",
		};
		const selected = new Set([
			accountEntryKey("claude", "work"),
			removedEntryKey(removed),
		]);
		const saved = buildSavedProjectAccounts(selected, AVAILABLE, [removed]);
		expect(saved).toEqual([
			{
				providerId: "claude",
				accountId: "work",
				providerIdentity: "claude-u1:org-1",
			},
			{
				providerId: "claude",
				accountId: "removed-still-checked",
				providerIdentity: "old-identity",
			},
		]);
	});

	it("keeps a re-signed slot unticked and preserves the old saved identity until explicitly changed (#4643)", () => {
		const oldEntry = {
			providerId: "claude",
			accountId: "work",
			providerIdentity: "claude-u-old:org-old",
		};
		const groups = summarizeProjectAccounts([oldEntry], AVAILABLE);
		expect(groups).toEqual([
			{
				providerId: "claude",
				providerLabel: "Claude Code",
				items: [
					{
						key: "claude\0work\0claude-u-old:org-old",
						label: "work",
						warn: "removed",
					},
				],
			},
		]);

		const initial = initialSelectedProjectAccountKeys([oldEntry], AVAILABLE);
		expect(initial.has(accountEntryKey("claude", "work"))).toBe(false);
		expect(initial.has(removedEntryKey(oldEntry))).toBe(true);

		// Saving without ticking the new login keeps ONLY the old saved identity.
		expect(
			buildSavedProjectAccounts(initial, AVAILABLE, [oldEntry], [oldEntry]),
		).toEqual([oldEntry]);

		// Explicitly ticking the new login allows both without colliding.
		const withBoth = new Set(initial);
		withBoth.add(accountEntryKey("claude", "work"));
		expect(
			buildSavedProjectAccounts(withBoth, AVAILABLE, [oldEntry], [oldEntry]),
		).toEqual([
			{
				providerId: "claude",
				accountId: "work",
				providerIdentity: "claude-u1:org-1",
			},
			oldEntry,
		]);
	});

	it("preserves a saved providerIdentity when the login's identity could not be read (#4643)", () => {
		const fallbackAvailable: readonly SelectableProjectAccount[] = [
			{ providerId: "claude", accountId: "work", label: "Work" },
			{ providerId: "claude", accountId: "personal", label: "Personal" },
		];
		const existingSaved = [
			{
				providerId: "claude",
				accountId: "work",
				providerIdentity: "claude-u1:org-1",
			},
		];
		const selected = new Set([
			accountEntryKey("claude", "work"),
			accountEntryKey("claude", "personal"),
		]);
		expect(
			buildSavedProjectAccounts(selected, fallbackAvailable, [], existingSaved),
		).toEqual([
			{
				providerId: "claude",
				accountId: "work",
				providerIdentity: "claude-u1:org-1",
			},
			{
				providerId: "claude",
				accountId: "personal",
			},
		]);
	});

	it("fails closed as loadFailed when a per-project read errors or returns null instead of showing Any account (#4643)", () => {
		const isUnreadable = (err: unknown) =>
			typeof err === "object" &&
			err !== null &&
			"code" in err &&
			(err as { code?: string }).code === "project_accounts_unreadable";

		expect(
			resolveProjectAccountsRowState({
				projectId: "proj-a",
				projectName: "Project A",
				needsDetailRead: true,
				detail: null,
				readError: new Error("transport timeout"),
				isUnreadable,
			}),
		).toEqual({
			projectId: "proj-a",
			projectName: "Project A",
			restricted: true,
			accounts: [],
			outsideAgents: [],
			loadFailed: true,
		});

		expect(
			resolveProjectAccountsRowState({
				projectId: "proj-a",
				projectName: "Project A",
				needsDetailRead: true,
				detail: null,
				readError: undefined,
				isUnreadable,
			}),
		).toEqual({
			projectId: "proj-a",
			projectName: "Project A",
			restricted: true,
			accounts: [],
			outsideAgents: [],
			loadFailed: true,
		});

		expect(
			resolveProjectAccountsRowState({
				projectId: "proj-b",
				projectName: "Project B",
				needsDetailRead: true,
				detail: null,
				readError: { code: "project_accounts_unreadable" },
				isUnreadable,
			}),
		).toEqual({
			projectId: "proj-b",
			projectName: "Project B",
			restricted: true,
			accounts: [],
			outsideAgents: [],
			unreadable: true,
		});
	});
});
