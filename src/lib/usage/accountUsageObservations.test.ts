import { describe, expect, it } from "vitest";
import type { UsageRecentReport } from "@/lib/ipc";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import { codexLogin, servedLogin } from "@/test/loginUsageFixture";
import type { AccountProfile } from "@/types";

const NOW = 1_800_000_000;

const empty: UsageRecentReport = {
	claude: {} as UsageRecentReport["claude"],
	codex: {} as UsageRecentReport["codex"],
	codexAccounts: [],
	codexLogins: [],
};

const codexPool: AccountProfile[] = [
	{ id: "acc-a", provider: "codex", name: "a", dir: "/accounts/codex-a" },
	{ id: "acc-b", provider: "codex", name: "b", dir: "/accounts/codex-b" },
];

describe("accountUsageObservations", () => {
	it("keys Codex readings by credential id and trusts only fresh checks", () => {
		const report: UsageRecentReport = {
			...empty,
			codexLogins: [
				{
					credentialId: "acc-a",
					capturedAt: NOW - 60,
					attemptedAt: NOW - 60,
					error: null,
					rateLimits: [
						{ limitId: "codex", usedPercent: 42, resetsAt: NOW + 900 } as never,
					],
				},
				{
					credentialId: "acc-b",
					capturedAt: NOW - 45 * 60,
					attemptedAt: NOW - 45 * 60,
					error: null,
					rateLimits: [{ limitId: "codex", usedPercent: 5 } as never],
				},
			].map(codexLogin),
		};
		expect(accountUsageObservations("codex", report, codexPool, NOW)).toEqual([
			{ credentialId: "acc-a", usedPercent: 42, usedPercentWeekly: null, resetsAtSec: NOW + 900, observedAtSec: NOW - 60 },
			{ credentialId: "acc-b", usedPercent: 5, usedPercentWeekly: null, resetsAtSec: null, observedAtSec: null },
		]);
	});

	it("marks a failed Codex probe as unobserved even when old readings remain", () => {
		const report: UsageRecentReport = {
			...empty,
			codexLogins: [
				{
					credentialId: "acc-a",
					capturedAt: NOW - 60,
					attemptedAt: NOW - 10,
					error: "codex_usage_not_signed_in",
					rateLimits: [{ limitId: "codex", usedPercent: 10 } as never],
				},
			].map(codexLogin),
		};
		expect(accountUsageObservations("codex", report, [codexPool[0]!], NOW)).toEqual([
			{ credentialId: "acc-a", usedPercent: 10, usedPercentWeekly: null, resetsAtSec: null, observedAtSec: null },
		]);
	});

	it("reads a Claude account's limits by credential id as the report serves them", () => {
		const pool: AccountProfile[] = [
			{ id: "acc-c", provider: "claude", name: "c", dir: "/Users/x/.dure/accounts/claude-c" },
			{ id: "acc-d", provider: "claude", name: "d", dir: "/Users/x/.dure/accounts/claude-d" },
			{ id: "acc-e", provider: "claude", name: "e", dir: "/Users/x/.dure/accounts/claude-e" },
		];
		const report: UsageRecentReport = {
			...empty,
			claudeLogins: [
				servedLogin("acc-c", {
					capturedAt: NOW - 60,
					fiveHour: { usedPercent: 4, resetsAt: NOW + 18_000 },
					weekly: { usedPercent: 31, resetsAt: NOW + 10_000 },
				}),
				// An inactive account no statusLine has seen is observed too.
				servedLogin("acc-d", {
					capturedAt: NOW - 30,
					weekly: { usedPercent: 12, resetsAt: NOW + 20_000 },
				}),
			],
		};
		expect(accountUsageObservations("claude", report, pool, NOW)).toEqual([
			{ credentialId: "acc-c", usedPercent: 4, usedPercentWeekly: 31, resetsAtSec: NOW + 10_000, observedAtSec: NOW - 60 },
			{ credentialId: "acc-d", usedPercent: null, usedPercentWeekly: 12, resetsAtSec: NOW + 20_000, observedAtSec: NOW - 30 },
			{ credentialId: "acc-e", usedPercent: null, usedPercentWeekly: null, resetsAtSec: null, observedAtSec: null },
		]);
	});

	it("has nothing to say for providers without account meters", () => {
		expect(accountUsageObservations("gemini", empty, [], NOW)).toEqual([]);
	});

	it("reads a remote backend's login only as that backend observed it, never by a local ID it shares", () => {
		const nowSec = NOW;
		// This computer read its own acc-a and acc-b: other logins.
		const report: UsageRecentReport = {
			...empty,
			codexLogins: ["acc-a", "acc-b"].map((credentialId) =>
				codexLogin({
					credentialId,
					capturedAt: NOW - 60,
					attemptedAt: NOW - 60,
					error: null,
					rateLimits: [{ limitId: "codex", usedPercent: 99 } as never],
				}),
			),
		};
		const [observed, unread] = accountUsageObservations(
			"codex",
			report,
			[
				{
					id: "acc-a",
					reading: {
						signedIn: true,
						usage: {
							capturedAtMs: (nowSec - 60) * 1000,
							fiveHour: { usedPercent: 30, resetsAtMs: (nowSec + 600) * 1000 },
							weekly: { usedPercent: 12, resetsAtMs: (nowSec + 9000) * 1000 },
							modelWeekly: [],
							otherWindows: [],
							groupWindows: [],
							quotaGroups: [],
							separateLimits: [],
							credits: null,
							resetWindows: [],
							source: null,
							usageResetsAvailable: null,
							lastCheck: null,
						},
					},
				},
				{ id: "acc-b" },
			],
			nowSec,
		);
		expect(observed).toEqual({
			credentialId: "acc-a",
			usedPercent: 30,
			usedPercentWeekly: 12,
			resetsAtSec: nowSec + 600,
			observedAtSec: nowSec - 60,
		});
		expect(unread).toEqual({
			credentialId: "acc-b",
			usedPercent: null,
			usedPercentWeekly: null,
			resetsAtSec: null,
			observedAtSec: null,
		});
	});
});

it("names the one model whose own limit is full while the account has room for others (#4493)", () => {
	const pool: AccountProfile[] = [
		{ id: "acc-c", provider: "claude", name: "c", dir: "/accounts/claude-c" },
	];
	const limit = (weekly: number, model: string | null, capturedAt = NOW - 60) =>
		accountUsageObservations(
			"claude",
			{
				...empty,
				claudeLogins: [
					servedLogin("acc-c", {
						capturedAt,
						weekly: { usedPercent: weekly, resetsAt: NOW + 10_000 },
						modelWeekly: [{ model: "Opus", usedPercent: 100, resetsAt: NOW + 9_000 }],
					}),
				],
			},
			pool,
			NOW,
			model,
		)[0]?.full;
	expect(limit(30, "claude-opus-4-1")).toEqual({ model: "Opus", resetsAtMs: (NOW + 9_000) * 1000 });
	// Use only grows until the reset, however old the reading.
	expect(limit(30, "claude-opus-4-1", NOW - 90 * 60)).toEqual({ model: "Opus", resetsAtMs: (NOW + 9_000) * 1000 });
	expect(limit(30, "claude-sonnet-4-5")).toBeUndefined();
	expect(limit(30, null)).toBeUndefined();
	// A full week over every model is the account's own limit.
	expect(limit(100, "claude-opus-4-1")).toEqual({ resetsAtMs: (NOW + 10_000) * 1000 });
	expect(limit(100, null, NOW - 90 * 60)).toEqual({ resetsAtMs: (NOW + 10_000) * 1000 });
});

it("reads an Antigravity account by the quota group of the agent's model (#1925)", () => {
	const pool: AccountProfile[] = [
		{ id: "acc-g", provider: "antigravity", name: "g", dir: "/accounts/antigravity-g" },
	];
	const read = (model: string | null, claudeUsed: number | null) =>
		accountUsageObservations(
			"antigravity",
			{
				...empty,
				antigravityLogins: [
					servedLogin("acc-g", {
						capturedAt: NOW - 60,
						groupWindows: [
							{ group: "Gemini Models", window: "5h", usedPercent: 100, resetsAt: NOW + 900 },
							...(claudeUsed === null
								? []
								: [{ group: "Claude and GPT models", window: "5h", usedPercent: claudeUsed, resetsAt: NOW + 900 }]),
						],
						quotaGroups: ["Gemini Models", "Claude and GPT models"],
					}),
				],
			},
			pool,
			NOW,
			model,
		)[0];
		const full = (model: string | null, claudeUsed: number | null) => read(model, claudeUsed)?.full;
		expect(read("claude-opus-5", 40)?.usedPercent).toBe(40);
	expect(full("gemini-4-neon", 40)).toEqual({ model: "Gemini Models", resetsAtMs: (NOW + 900) * 1000 });
	expect(full("claude-opus-5", 40)).toBeUndefined();
	expect(full(null, 40)).toBeUndefined();
	// Room for other models is said only where a reading shows it.
	expect(full("gemini-4-neon", 100)).toEqual({ resetsAtMs: (NOW + 900) * 1000 });
	expect(full("gemini-4-neon", null)).toEqual({ resetsAtMs: (NOW + 900) * 1000 });
	// A window that reset since the reading fills nothing.
	const [reset] = accountUsageObservations(
		"antigravity",
		{
			...empty,
			antigravityLogins: [
				servedLogin("acc-g", {
					capturedAt: NOW - 1_200,
					groupWindows: [{ group: "Gemini Models", window: "5h", usedPercent: 100, resetsAt: NOW - 600 }],
					quotaGroups: ["Gemini Models"],
				}),
			],
		},
		pool,
		NOW,
		"gemini-4-neon",
	);
	expect(reset?.usedPercent).toBeNull();
	expect(reset?.full).toBeUndefined();
});
