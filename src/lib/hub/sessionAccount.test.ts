import { describe, expect, it } from "vitest";
import type { UsageRecentReport } from "@/lib/ipc";
import {
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import { servedLogin } from "@/test/loginUsageFixture";
import type { AccountProfile, Agent } from "@/types";
import {
	type SessionAccountReadings,
	sessionAccountChoices,
	sessionAccountSummary,
	sessionAccountSwitchable,
	sessionAccountUsageObservable,
} from "./sessionAccount";

const accounts: AccountProfile[] = [
	{
		id: "acct-work",
		provider: "claude",
		name: "Work",
		dir: "/profiles/claude-work",
	},
	{
		id: "acct-spare",
		provider: "claude",
		name: "Spare",
		dir: "/profiles/claude-spare",
	},
	{
		id: "acct-codex",
		provider: "codex",
		name: "Codex",
		dir: "/profiles/codex",
	},
];

function agent(overrides: Partial<Agent> = {}): Agent {
	return {
		id: "agent-1",
		provider: "claude",
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId: "hmux-1",
			workspaceId: "ws-1",
			credentialId: "acct-work",
		},
		...overrides,
	} as Agent;
}

const nowSec = 1_000;
const work = servedLogin("acct-work", {
	capturedAt: nowSec,
	fiveHour: { usedPercent: 100, resetsAt: nowSec + 5_400 },
	weekly: { usedPercent: 40, resetsAt: null },
});
const report = { claudeLogins: [work] } as unknown as UsageRecentReport;

describe("sessionAccountSummary", () => {
	it("keeps a server-only login distinct from the default", () => {
		expect(sessionAccountSummary(agent(), [])).toEqual({ label: "acct-work" });
	});

	it("names the account the selector shows, and nothing for the default", () => {
		expect(sessionAccountSummary(agent(), accounts)).toEqual({ label: "Work" });
		expect(
			sessionAccountSummary(
				agent({
					executionProfile: { kind: "provider_default" },
				} as Partial<Agent>),
				accounts,
			),
		).toEqual({});
	});

	it("names the account of a login that goes by its folder's name, as the selector does (#3901)", () => {
		// A login registered from the CLI is the agent's reference, while the
		// app's account for that folder has its own ID.
		const onFolder = agent({
			executionProfile: { kind: "credential_reference" as const, reference_id: "claude-work", credential_generation: null },
		} as Partial<Agent>);
		expect(sessionAccountSummary(onFolder, accounts)).toEqual({ label: "Work" });
		const current = sessionAccountChoices(
			onFolder,
			appAccountChoices("claude", accounts),
		).filter((choice) => choice.current);
		// Not the default, which the sheet marked before.
		expect(current.map((choice) => choice.accountId)).toEqual(["acct-work"]);
	});

	it("takes neither of two accounts whose folders have that name: no row is marked", () => {
		const onFolder = agent({
			executionProfile: { kind: "credential_reference" as const, reference_id: "claude-work", credential_generation: null },
		} as Partial<Agent>);
		const twice: AccountProfile[] = [
			...accounts,
			{ id: "acct-old", provider: "claude", name: "Old work", dir: "/backup/claude-work" },
		];
		// Neither account's name: the login's own, from its registration.
		expect(sessionAccountSummary(onFolder, twice)).toEqual({ label: "work" });
		// A wrong mark would refuse a real switch to that account as already
		// current.
		expect(
			sessionAccountChoices(onFolder, appAccountChoices("claude", twice)).filter(
				(choice) => choice.current,
			),
		).toEqual([]);
	});

	it("names a login no account here lists by its registration, by its ID where that names no folder, and a server's by its ID (#3901)", () => {
		const on = (reference_id: string) =>
			agent({
				executionProfile: {
					kind: "credential_reference",
					reference_id,
					credential_generation: null,
				},
			} as Partial<Agent>);
		expect(sessionAccountSummary(on("claude-team"), accounts)).toEqual({ label: "team" });
		// Never the desktop's words for an unnamed login: the phone shows the
		// label as sent.
		expect(sessionAccountSummary(on("acct-gone"), accounts)).toEqual({ label: "acct-gone" });
		// A remote backend's login is not this computer's to name: not by
		// its registration, and not by an account here whose folder has its
		// name. Only the account with that very ID names it, as before.
		expect(sessionAccountSummary(on("claude-team"), accounts, true)).toEqual({
			label: "claude-team",
		});
		expect(sessionAccountSummary(on("claude-work"), accounts, true)).toEqual({
			label: "claude-work",
		});
		expect(sessionAccountSummary(on("acct-work"), accounts, true)).toEqual({
			label: "Work",
		});
		// A queued switch's target reads the same way.
		expect(
			sessionAccountSummary(
				agent({
					pendingCredentialSwitch: {
						targetCredentialId: "claude-team",
						sourceCredentialId: "acct-work",
					},
				} as Partial<Agent>),
				accounts,
			),
		).toEqual({ label: "Work", pending: { label: "team" } });
	});

	it("carries a queued switch, including one back to the default", () => {
		const queued = (targetCredentialId: string | null) =>
			agent({
				pendingCredentialSwitch: {
					targetCredentialId,
					sourceCredentialId: "acct-work",
				},
			} as Partial<Agent>);
		expect(sessionAccountSummary(queued("acct-spare"), accounts)).toEqual({
			label: "Work",
			pending: { label: "Spare" },
		});
		expect(sessionAccountSummary(queued(null), accounts)).toEqual({
			label: "Work",
			pending: {},
		});
	});

	// The phone's pending line is computed here from what the agent's
	// backend keeps for the agent's rest (#3902).
	it("carries the account that waits at the agent's backend, and none for a change that ended", () => {
		const waiting = (choice: object, cause?: string) =>
			agent({
				atRest: {
					changeId: "change-1",
					askedRevision: 7,
					choice,
					askedAtMs: 1,
					deadlineMs: 2,
					...(cause !== undefined && { cause }),
				},
			} as Partial<Agent>);
		expect(
			sessionAccountSummary(
				waiting({ account: { id: "acct-spare" }, model: { id: "opus" } }),
				accounts,
			),
		).toEqual({ label: "Work", pending: { label: "Spare" } });
		expect(
			sessionAccountSummary(waiting({ account: { id: null } }), accounts),
		).toEqual({ label: "Work", pending: {} });
		// The phone has no words for a change that ended: it never applies,
		// so the phone shows no switch as pending.
		expect(
			sessionAccountSummary(
				waiting({ account: { id: "acct-spare" } }, "deadline_passed"),
				accounts,
			),
		).toEqual({ label: "Work" });
	});

	it("does not call a model, an effort or a move into Chat that waits an account switch", () => {
		const settingsOnly = agent({
			atRest: {
				changeId: "change-1",
				askedRevision: 7,
				choice: {
					model: { id: "opus" },
					interactionProfile: "structured_protocol",
				},
				askedAtMs: 1,
				deadlineMs: 2,
			},
		} as Partial<Agent>);
		expect(sessionAccountSummary(settingsOnly, accounts)).toEqual({
			label: "Work",
		});
	});

	/** Absent is the capability: the phone offers no switch the transition would refuse. */
	it("is absent where the selector's transition cannot run", () => {
		expect(sessionAccountSwitchable(agent())).toBe(true);
		const unsupported = agent({
			provider: "gemini",
			runtimeBinding: undefined,
		});
		expect(sessionAccountSwitchable(unsupported)).toBe(false);
		expect(sessionAccountSummary(unsupported, accounts)).toBeUndefined();
	});
});

const unread: SessionAccountReadings = {
	usage: null,
	nowSec: 0,
	agentRan: null,
};

const ranOn = (referenceId: string) => ({
	schemaVersion: 1 as const,
	providerId: "claude",
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});

describe("sessionAccountChoices and the row in use (#3901)", () => {
	const on = (reference_id: string) =>
		agent({
			executionProfile: {
				kind: "credential_reference",
				reference_id,
				credential_generation: null,
			},
		} as Partial<Agent>);
	const inUse = (who: Agent, pool = appAccountChoices("claude", accounts)) =>
		sessionAccountChoices(who, pool)
			.filter((choice) => choice.current)
			.map((choice) => choice.accountId);

	it("marks the default only for the provider's own login", () => {
		expect(
			inUse(agent({ executionProfile: { kind: "provider_default" } } as Partial<Agent>)),
		).toEqual([null]);
		expect(inUse(on("acct-spare"))).toEqual(["acct-spare"]);
	});

	it("marks no row for a login the pool does not list, a server's included: unknown is not the default", () => {
		// No account here has it.
		expect(inUse(on("claude-team"))).toEqual([]);
		// A server's login among this computer's accounts.
		expect(inUse(on("acct-on-the-server"))).toEqual([]);
		// A remote backend's registry that does not list the login either.
		expect(
			inUse(
				on("acct-work"),
				registryLoginChoices("claude", {
					profiles: [ranOn("claude-spare")],
					policy: null,
					logins: null,
				}),
			),
		).toEqual([]);
	});
});

describe("sessionAccountChoices", () => {
	it("lists the default and the provider's pool with the selector's usage", () => {
		expect(
			sessionAccountChoices(agent(), appAccountChoices("claude", accounts), {
				...unread,
				usage: report,
				nowSec,
			}),
		).toEqual([
			{ accountId: null, current: false, pending: false },
			{
				accountId: "acct-work",
				label: "Work",
				current: true,
				pending: false,
				usage: { usedPercent: 100, window: "five_hour", resetsIn: "1h 30m" },
			},
			{
				accountId: "acct-spare",
				label: "Spare",
				current: false,
				pending: false,
			},
		]);
	});

	/** The account row's separate limits cross as numbers and the provider's
	 * names: a model's own weekly window that is full while the account's
	 * weekly window still has room, and a window Dure does not know by its
	 * key. One the account has not used, or whose reset has passed, says
	 * nothing about which account to pick. */
	it("sends each separate limit in use with its reset", () => {
		const spareLogin = servedLogin("acct-spare", {
			capturedAt: nowSec,
			fiveHour: { usedPercent: 20, resetsAt: nowSec + 3_600 },
			weekly: { usedPercent: 40, resetsAt: nowSec + 3 * 86_400 },
			modelWeekly: [
				{ model: "Fable 5.1", usedPercent: 100, resetsAt: nowSec + 93_600 },
				{ model: "Opus", usedPercent: 0, resetsAt: null },
				{ model: "Sonnet", usedPercent: 64, resetsAt: nowSec - 1 },
			],
			otherWindows: [{ name: "seven_day_lantern", usedPercent: 7, resetsAt: null }],
		});
		const spare = sessionAccountChoices(agent(), appAccountChoices("claude", accounts), {
			...unread,
			usage: { ...report, claudeLogins: [work, spareLogin] },
			nowSec,
		})[2];
		expect(spare).toEqual({
			accountId: "acct-spare",
			label: "Spare",
			current: false,
			pending: false,
			usage: { usedPercent: 20, window: "five_hour", resetsIn: "1h" },
			separateLimits: [
				{
					name: "Fable 5.1",
					usedPercent: 100,
					window: "weekly",
					resetsIn: "1d 2h",
				},
				// A window Dure does not know goes without a name: the phone
				// says it in its own words, never the response's identifier.
				{ usedPercent: 7 },
			],
		});
	});

	it("sends each group of an Antigravity account by its fullest quota, so a full group stays in sight", () => {
		const quota = (group: string, window: string, usedPercent: number) => ({
			group,
			window,
			usedPercent,
			resetsAt: nowSec + 3_600,
		});
		const agy: AccountProfile = {
			id: "acct-agy",
			provider: "antigravity",
			name: "Agy",
			dir: "/profiles/antigravity-agy",
		};
		const [, choice] = sessionAccountChoices(
			agent({ provider: "antigravity" }),
			appAccountChoices("antigravity", [agy]),
			{
				...unread,
				usage: {
					...report,
					antigravityLogins: [
						servedLogin("acct-agy", {
							capturedAt: nowSec,
							groupWindows: [
								quota("Gemini Models", "5h", 23),
								quota("Claude and GPT models", "5h", 100),
								quota("Claude and GPT models", "weekly", 8),
							],
						}),
					],
				},
				nowSec,
			},
		);
		expect(choice).toMatchObject({ accountId: "acct-agy" });
		expect(choice).not.toHaveProperty("usage");
		expect(choice.separateLimits).toEqual([
			{ name: "Gemini Models", usedPercent: 23, window: "five_hour", resetsIn: "1h" },
			{ name: "Claude and GPT models", usedPercent: 100, window: "five_hour", resetsIn: "1h" },
		]);
	});

	/** Whether an Agent ran is the hosting backend's fact about a registered
	 * account. The default account has no registered ID, so it is never
	 * marked, and an account the backend never registered ran none there. */
	it("marks each registered account with whether its backend ran an Agent on it", () => {
		const choices = sessionAccountChoices(agent(), appAccountChoices("claude", accounts), {
			...unread,
			agentRan: [ranOn("acct-work")],
		});
		expect(choices[0]).not.toHaveProperty("agentRan");
		expect(choices[1]).toMatchObject({
			accountId: "acct-work",
			agentRan: true,
		});
		expect(choices[2]).toMatchObject({
			accountId: "acct-spare",
			agentRan: false,
		});
	});

	it("marks no account when the backend does not say", () => {
		for (const choice of sessionAccountChoices(agent(), appAccountChoices("claude", accounts), unread)) {
			expect(choice).not.toHaveProperty("agentRan");
		}
	});

	it("lists a remote backend's logins as that backend observed them, on the session's login under any of its IDs", () => {
		const registered = (referenceId: string, credentialGeneration: string) => ({
			schemaVersion: 1 as const,
			providerId: "claude",
			referenceId,
			credentialGeneration,
		});
		const pool = registryLoginChoices("claude", {
			profiles: [
				registered("acct-work", "generation-work"),
				registered("claude-work", "generation-work"),
				registered("claude-home", "generation-home"),
			],
			policy: null,
			logins: new Map([
				[
					"generation-home",
					{
						signedIn: true,
						usage: {
							capturedAtMs: nowSec * 1000,
							fiveHour: { usedPercent: 30, resetsAtMs: (nowSec + 7_200) * 1000 },
							weekly: null,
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
				],
			]),
		});
		expect(sessionAccountChoices(agent(), pool, { ...unread, nowSec })).toEqual([
			{ accountId: null, current: false, pending: false },
			{ accountId: "claude-work", label: "work", current: true, pending: false },
			{
				accountId: "claude-home",
				label: "home",
				current: false,
				pending: false,
				usage: { usedPercent: 30, window: "five_hour", resetsIn: "2h" },
			},
		]);
	});

	it("never sends a profile directory", () => {
		const wire = JSON.stringify(
			sessionAccountChoices(agent(), appAccountChoices("claude", accounts), {
				...unread,
				usage: report,
				nowSec,
			}),
		);
		expect(wire).not.toContain("/profiles/");
	});

	it("reads no usage for a session on another host", () => {
		const remote = agent({
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "host-1",
				sessionId: "hmux-1",
				workspaceId: "ws-1",
				createIdempotencyKey: "create-1",
			},
		} as Partial<Agent>);
		const local = [{ id: "project-1", kind: "local" as const }];
		expect(sessionAccountUsageObservable(remote, local)).toBe(false);
		// A Chat agent has no terminal binding: its project says where it runs.
		const chat = agent({
			projectId: "project-1",
			runtimeBinding: undefined,
		});
		expect(sessionAccountUsageObservable(chat, local)).toBe(true);
		expect(
			sessionAccountUsageObservable(chat, [
				{ id: "project-1", kind: "ssh", sshHostId: "host-1" },
			]),
		).toBe(false);
	});
});
