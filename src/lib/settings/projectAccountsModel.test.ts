import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	accountEntryKey,
	buildSavedProjectAccounts,
	DEFAULT_ACCOUNT_ID,
	formatOutsideAgentsList,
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
						key: "claude\0work",
						label: "Work",
						warn: undefined,
					},
					{
						key: "claude\0personal",
						label: "Personal",
						warn: "signed_out",
					},
					{
						key: "claude\0old-acct",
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
						key: `codex\0${DEFAULT_ACCOUNT_ID}`,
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
		const selected = new Set([
			accountEntryKey("claude", "work"),
			accountEntryKey("claude", "removed-still-checked"),
		]);
		const saved = buildSavedProjectAccounts(selected, AVAILABLE, [
			{
				providerId: "claude",
				accountId: "removed-still-checked",
				providerIdentity: "old-identity",
			},
		]);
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

	it("does not match a slot re-signed into a different provider identity (#4643)", () => {
		const groups = summarizeProjectAccounts(
			[
				{
					providerId: "claude",
					accountId: "work",
					providerIdentity: "claude-u-old:org-old",
				},
			],
			AVAILABLE,
		);
		expect(groups).toEqual([
			{
				providerId: "claude",
				providerLabel: "Claude Code",
				items: [
					{
						key: "claude\0work",
						label: "work",
						warn: "removed",
					},
				],
			},
		]);
	});
});
