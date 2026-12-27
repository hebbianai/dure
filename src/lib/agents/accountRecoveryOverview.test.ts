import { describe, expect, it } from "vitest";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { agentFixture } from "@/test/agentFixtures";
import type { RegisteredLoginUsage } from "@/lib/usage/registeredLoginUsage";
import type { Agent, SshHostConfig } from "@/types";
import {
	backendProfileDisplayName,
	findAccountRecoveryRisks,
	liveAgentsByLogin,
	observeRecoveryChoices,
	recoveryProviders,
	summarizeBackendRecovery,
} from "./accountRecoveryOverview";

const nowSec = 1_797_000_000;
const resetMs = (nowSec + 3600) * 1000;

function usage(
	fiveHourPct: number | null,
	weeklyPct: number | null,
): RegisteredLoginUsage {
	return {
		capturedAtMs: nowSec * 1000,
		source: "check",
		fiveHour:
			fiveHourPct === null
				? null
				: { usedPercent: fiveHourPct, resetsAtMs: resetMs },
		weekly:
			weeklyPct === null
				? null
				: { usedPercent: weeklyPct, resetsAtMs: resetMs },
		modelWeekly: [],
		otherWindows: [],
		groupWindows: [],
		quotaGroups: [],
		separateLimits: [],
		resetWindows: [],
		credits: null,
		usageResetsAvailable: null,
		lastCheck: null,
	};
}

function remoteAgent(
	id: string,
	name: string,
	referenceId?: string,
	backendProfileId = "work-server",
): Agent {
	return agentFixture({
		id,
		name,
		provider: "codex",
		executionProfile:
			referenceId === undefined
				? { kind: "provider_default" }
				: {
						kind: "credential_reference",
						reference_id: referenceId,
						credential_generation: `gen-${referenceId}`,
					},
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
			interactionSessionId: `interaction-${id}`,
		},
	});
}

describe("accountRecoveryOverview", () => {
	it("returns only recovery-capable account providers without literal branching", () => {
		const providers = recoveryProviders();
		expect(providers).toContain("claude");
		expect(providers).toContain("codex");
		expect(providers).not.toContain("antigravity");
	});

	it("resolves human SSH Host names for remote backend profiles", () => {
		const hosts: SshHostConfig[] = [
			{
				id: "host-1",
				name: "Build box",
				host: "build.example.test",
				port: 2222,
				user: "dev",
				auth: "auto",
			},
		];
		expect(
			backendProfileDisplayName(
				{ id: "local", kind: "local", default: true },
				hosts,
				"This computer",
			),
		).toBe("This computer");
		expect(
			backendProfileDisplayName(
				{
					id: "remote-profile",
					kind: "ssh",
					default: false,
					target: {
						source: "ssh",
						hostId: "remote-profile",
						appHostId: "host-1",
						remote: { host: "build.example.test", port: 2222, user: "dev" },
					},
					missingCapabilities: [],
					protocolSupported: true,
				},
				hosts,
				"This computer",
			),
		).toBe("Build box");
	});

	it("groups live agents by normalized login and excludes exited agents", () => {
		const livePrimary = remoteAgent("a1", "Lead A", "codex-one");
		const liveDefault = remoteAgent("a2", "Lead B");
		const exited = remoteAgent("a3", "Old worker", "codex-one");
		const otherServer = remoteAgent("a4", "Other", "codex-one", "local");
		const grouped = liveAgentsByLogin({
			agents: [livePrimary, liveDefault, exited, otherServer],
			displayStates: { a1: "working", a2: "waiting", a3: "exited", a4: "working" },
			agentActivity: {},
			backendProfileId: "work-server",
			provider: "codex",
			choiceOf: (id) => id,
		});
		expect(grouped.totalLive).toBe(2);
		expect(grouped.byLogin.get("codex-one")).toEqual([livePrimary]);
		expect(grouped.defaultLoginAgents).toEqual([liveDefault]);
	});

	it("detects one grouped risk per unprotected high-usage login and prepares 1-click enablement", () => {
		const p1 = {
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: "codex-primary",
			credentialGeneration: "gen-codex-primary",
		};
		const p2 = {
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: "codex-backup",
			credentialGeneration: "gen-codex-backup",
		};
		const snapshot: RecoverySettingsSnapshot = {
			providerId: "codex",
			policy: null,
			profiles: [p1, p2],
			agentRan: null,
			ownConversations: null,
			names: new Map([
				["gen-codex-primary", "Primary"],
				["gen-codex-backup", "Backup"],
			]),
			logins: new Map([
				["gen-codex-primary", { signedIn: true, usage: usage(30, 88) }],
				["gen-codex-backup", { signedIn: true, usage: usage(10, 15) }],
			]),
			routeAuthority: testDureBackendRouteAuthority(
				"work-server",
				"gen-1",
				"work-server",
			),
		};
		const agents = [
			remoteAgent("a1", "Lead 1", "codex-primary"),
			remoteAgent("a2", "Lead 2", "codex-primary"),
			remoteAgent("a3", "Lead 3", "codex-primary"),
		];
		const risks = findAccountRecoveryRisks({
			backendProfileId: "work-server",
			backendName: "Work server",
			provider: "codex",
			snapshot,
			agents,
			displayStates: { a1: "working", a2: "waiting", a3: "working" },
			agentActivity: {},
			defaultLoginLabel: "System default",
			nowSec,
		});

		expect(risks).toHaveLength(1);
		expect(risks[0]).toMatchObject({
			backendProfileId: "work-server",
			backendName: "Work server",
			provider: "codex",
			loginKey: "codex-primary",
			loginName: "Primary",
			usedPercent: 88,
			window: "weekly",
			resetsAtMs: resetMs,
			reason: "disabled",
			canQuickEnable: true,
		});
		expect(risks[0].agents).toHaveLength(3);
		expect(risks[0].alternatives.map((a) => a.name)).toEqual(["Backup"]);
		// Includes both the registered source login (so `policy.shares(source)` is
		// true) and the single healthy alternative.
		expect(risks[0].quickEnableAccounts).toEqual([
			{ profile: p1, name: "Primary" },
			{ profile: p2, name: "Backup" },
		]);
	});

	it("returns no risk once recovery is enabled with both source and a healthy target", () => {
		const p1 = {
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: "codex-primary",
			credentialGeneration: "gen-codex-primary",
		};
		const p2 = {
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: "codex-backup",
			credentialGeneration: "gen-codex-backup",
		};
		const snapshot: RecoverySettingsSnapshot = {
			providerId: "codex",
			policy: {
				schemaVersion: 1,
				providerId: "codex",
				revision: 2,
				enabled: true,
				accounts: [
					{ profile: p1, name: "Primary" },
					{ profile: p2, name: "Backup" },
				],
				continueAfterReset: false,
				groups: [],
				activatedAtMs: 100,
				updatedAtMs: 100,
			},
			profiles: [p1, p2],
			agentRan: null,
			ownConversations: null,
			names: null,
			logins: new Map([
				["gen-codex-primary", { signedIn: true, usage: usage(30, 92) }],
				["gen-codex-backup", { signedIn: true, usage: usage(10, 20) }],
			]),
			routeAuthority: testDureBackendRouteAuthority(
				"work-server",
				"gen-1",
				"work-server",
			),
		};
		const risks = findAccountRecoveryRisks({
			backendProfileId: "work-server",
			backendName: "Work server",
			provider: "codex",
			snapshot,
			agents: [remoteAgent("a1", "Lead 1", "codex-primary")],
			displayStates: { a1: "working" },
			agentActivity: {},
			defaultLoginLabel: "System default",
			nowSec,
		});
		expect(risks).toEqual([]);
	});

	it("flags an enabled policy when the registered source login is left out of allowed accounts", () => {
		const p1 = {
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: "codex-primary",
			credentialGeneration: "gen-codex-primary",
		};
		const p2 = {
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: "codex-backup",
			credentialGeneration: "gen-codex-backup",
		};
		const snapshot: RecoverySettingsSnapshot = {
			providerId: "codex",
			policy: {
				schemaVersion: 1,
				providerId: "codex",
				revision: 2,
				enabled: true,
				accounts: [{ profile: p2, name: "Backup" }],
				continueAfterReset: false,
				groups: [],
				activatedAtMs: 100,
				updatedAtMs: 100,
			},
			profiles: [p1, p2],
			agentRan: null,
			ownConversations: null,
			names: new Map([
				["gen-codex-primary", "Primary"],
				["gen-codex-backup", "Backup"],
			]),
			logins: new Map([
				["gen-codex-primary", { signedIn: true, usage: usage(85, 40) }],
				["gen-codex-backup", { signedIn: true, usage: usage(5, 10) }],
			]),
			routeAuthority: testDureBackendRouteAuthority(
				"work-server",
				"gen-1",
				"work-server",
			),
		};
		const risks = findAccountRecoveryRisks({
			backendProfileId: "work-server",
			backendName: "Work server",
			provider: "codex",
			snapshot,
			agents: [remoteAgent("a1", "Lead 1", "codex-primary")],
			displayStates: { a1: "working" },
			agentActivity: {},
			defaultLoginLabel: "System default",
			nowSec,
		});
		expect(risks).toHaveLength(1);
		expect(risks[0].reason).toBe("source_unlisted");
		expect(risks[0].canQuickEnable).toBe(true);
		expect(risks[0].quickEnableAccounts).toEqual([
			{ profile: p2, name: "Backup" },
			{ profile: p1, name: "Primary" },
		]);
	});

	it("does not offer 1-click enable when multiple alternatives exist or alternatives are signed out", () => {
		const profiles = ["one", "two", "three"].map((suffix) => ({
			schemaVersion: 1 as const,
			providerId: "codex",
			referenceId: `codex-${suffix}`,
			credentialGeneration: `gen-codex-${suffix}`,
		}));
		const snapshot: RecoverySettingsSnapshot = {
			providerId: "codex",
			policy: null,
			profiles,
			agentRan: null,
			ownConversations: null,
			names: null,
			logins: new Map([
				["gen-codex-one", { signedIn: true, usage: usage(90, 90) }],
				["gen-codex-two", { signedIn: true, usage: usage(20, 20) }],
				["gen-codex-three", { signedIn: true, usage: usage(10, 10) }],
			]),
			routeAuthority: testDureBackendRouteAuthority(
				"work-server",
				"gen-1",
				"work-server",
			),
		};
		const risks = findAccountRecoveryRisks({
			backendProfileId: "work-server",
			backendName: "Work server",
			provider: "codex",
			snapshot,
			agents: [remoteAgent("a1", "Lead 1", "codex-one")],
			displayStates: { a1: "working" },
			agentActivity: {},
			defaultLoginLabel: "System default",
			nowSec,
		});
		expect(risks).toHaveLength(1);
		// Lowest-usage alternative first, but user must choose among 2 candidates.
		expect(risks[0].alternatives.map((alt) => alt.id)).toEqual([
			"codex-three",
			"codex-two",
		]);
		expect(risks[0].canQuickEnable).toBe(false);
	});

	it("projects observed usage and running agents onto recovery choices", () => {
		const agent = remoteAgent("a1", "Lead 1", "codex-one");
		const observed = observeRecoveryChoices({
			choices: [
				{
					id: "codex-one",
					name: "One",
					reading: { signedIn: true, usage: usage(42, 85) },
				},
				{
					id: "codex-two",
					name: "Two",
					reading: { signedIn: false, usage: null },
				},
			],
			runningByLogin: new Map([["codex-one", [agent]]]),
			nowSec,
		});
		expect(observed[0].runningAgents).toEqual([agent]);
		expect(observed[0].tightest?.usedPercent).toBe(85);
		expect(observed[0].meter).toMatchObject({ pct: 85, window: "weekly" });
		expect(observed[1].signedIn).toBe(false);
		expect(observed[1].meter).toBeNull();
	});

	it("summarizes per-provider recovery protection on a server row", () => {
		const summary = summarizeBackendRecovery({
			providers: ["codex", "claude"],
			policies: new Map([
				["codex", null],
				[
					"claude",
					{
						schemaVersion: 1,
						providerId: "claude",
						revision: 1,
						enabled: true,
						accounts: [
							{
								profile: {
									schemaVersion: 1,
									providerId: "claude",
									referenceId: "claude-a",
									credentialGeneration: "gen-a",
								},
								name: "A",
							},
						],
						continueAfterReset: false,
						groups: [],
						activatedAtMs: 1,
						updatedAtMs: 1,
					},
				],
			]),
			registeredCounts: new Map([
				["codex", 2],
				["claude", 1],
			]),
			liveCounts: new Map([
				["codex", 4],
				["claude", 1],
			]),
		});
		expect(summary).toEqual([
			{
				provider: "codex",
				enabled: false,
				allowedCount: 0,
				registeredCount: 2,
				liveAgentCount: 4,
				unprotected: true,
			},
			{
				provider: "claude",
				enabled: true,
				allowedCount: 1,
				registeredCount: 1,
				liveAgentCount: 1,
				unprotected: false,
			},
		]);
	});
});
