import type {
	RecoveryAccount,
	RecoveryGroup,
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import type { AgentRecoveryFacts } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { accountChoiceName } from "@/lib/agents/agentAccountChoices";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import {
	type AgentDisplayState,
	presentedAgentDisplayState,
} from "@/lib/agents/agentStateModel";
import {
	accountProviders,
	recoveryMovesAccounts,
} from "@/lib/agents/providers";
import {
	type AccountChoice,
	accountChoices,
} from "@/lib/agents/registeredLoginAccounts";
import { reachesSshHost } from "@/lib/cli/backendPresentationTarget";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import type { DureBackendProfileChoice, DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	type AccountUsageMeter,
	loginGeneralLimits,
	registeredLoginMeter,
} from "@/lib/usage/accountUsageMeter";
import type {
	AccountProfile,
	Agent,
	AgentActivity,
	Provider,
	SshHostConfig,
} from "@/types";

/** Sentinel key for live agents running on a provider's default login
 * (`ProviderDefault`) rather than a registered credential profile. */
const DEFAULT_LOGIN_KEY = "__provider_default__";

/** Observed 5-hour or weekly usage share at or above which an unprotected
 * login with live agents warrants a quiet proactive recovery prompt. */
const RECOVERY_RISK_PERCENT = 80;

/** Providers whose automatic recovery may move agents between accounts. */
export function recoveryProviders(): Provider[] {
	return accountProviders().filter(recoveryMovesAccounts);
}

/** Human display name for a backend profile: its linked SSH Host's name when
 * available, otherwise its profile ID, or `thisComputerLabel` for local. */
export function backendProfileDisplayName(
	profile: DureBackendProfileChoice | DureBackendProfileSummary,
	sshHosts: readonly SshHostConfig[],
	thisComputerLabel: string,
): string {
	if (profile.kind === "local") return thisComputerLabel;
	const target = "target" in profile ? profile.target : undefined;
	if (target?.source === "ssh") {
		const linked =
			target.appHostId !== undefined
				? sshHosts.find(
						(host) => host.id === target.appHostId && reachesSshHost(target, host),
					)
				: undefined;
		if (linked) return linked.name;
		const matching = sshHosts.filter((host) => reachesSshHost(target, host));
		if (matching.length === 1) return matching[0].name;
	}
	const byId = sshHosts.find((host) => host.id === profile.id);
	return byId?.name ?? profile.id;
}

export interface LiveAgentsByLogin {
	readonly byLogin: ReadonlyMap<string, readonly Agent[]>;
	readonly defaultLoginAgents: readonly Agent[];
	readonly totalLive: number;
}

/** Groups non-exited agents running on `(backendProfileId, provider)` by their
 * normalized login choice ID (or `DEFAULT_LOGIN_KEY` for `ProviderDefault`). */
export function liveAgentsByLogin({
	agents,
	displayStates,
	agentActivity,
	backendProfileId,
	provider,
	choiceOf,
}: {
	agents: readonly Agent[];
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>;
	agentActivity: Readonly<Record<string, AgentActivity | undefined>>;
	backendProfileId: string;
	provider: Provider;
	choiceOf: (id: string) => string;
}): LiveAgentsByLogin {
	const grouped = new Map<string, Agent[]>();
	const defaultLoginAgents: Agent[] = [];
	let totalLive = 0;
	for (const agent of agents) {
		if (
			agent.provider !== provider ||
			agentBackendProfileId(agent) !== backendProfileId
		) {
			continue;
		}
		const state = presentedAgentDisplayState(
			displayStates[agent.id],
			agentActivity[agent.id],
		);
		if (state === "exited") continue;
		totalLive += 1;
		const ref = agentCredentialReferenceId(agent);
		if (ref === undefined) {
			defaultLoginAgents.push(agent);
			continue;
		}
		const key = choiceOf(ref);
		const bucket = grouped.get(key) ?? [];
		bucket.push(agent);
		grouped.set(key, bucket);
	}
	return { byLogin: grouped, defaultLoginAgents, totalLive };
}

interface TightestLoginWindow {
	readonly usedPercent: number;
	readonly window: "5h" | "weekly";
	readonly resetsAtMs: number | null;
}

/** The tightest current (not yet reset) 5-hour or weekly window from an
 * observed login usage reading. Returns null when neither window is observed. */
function tightestObservedLoginWindow(
	choice: Pick<AccountChoice, "reading">,
	nowSec: number,
): TightestLoginWindow | null {
	const usage = choice.reading?.usage ?? null;
	if (!usage) return null;
	const general = loginGeneralLimits(usage, nowSec);
	const candidates: TightestLoginWindow[] = [];
	if (general.usedPercent != null) {
		candidates.push({
			usedPercent: general.usedPercent,
			window: "5h",
			resetsAtMs:
				general.resetsAt === null ? null : Math.round(general.resetsAt * 1000),
		});
	}
	if (general.usedPercentWeekly != null) {
		candidates.push({
			usedPercent: general.usedPercentWeekly,
			window: "weekly",
			resetsAtMs:
				general.weeklyResetsAt === null
					? null
					: Math.round(general.weeklyResetsAt * 1000),
		});
	}
	if (candidates.length === 0) return null;
	return candidates.reduce((tightest, current) =>
		current.usedPercent > tightest.usedPercent ? current : tightest,
	);
}

/** Tightest current window from an already-computed `AccountUsageMeter` (such
 * as local `ProviderDefault` usage from `UsageRecentReport`). */
function tightestMeterWindow(
	meter: AccountUsageMeter | null | undefined,
): TightestLoginWindow | null {
	if (!meter || meter.pct == null || meter.window == null) return null;
	return {
		usedPercent: meter.pct,
		window: meter.window === "weekly" ? "weekly" : "5h",
		resetsAtMs: null,
	};
}

export interface RecoveryChoiceObservation {
	readonly choice: AccountChoice;
	readonly meter: AccountUsageMeter | null;
	readonly signedIn: boolean | null;
	readonly tightest: TightestLoginWindow | null;
	readonly runningAgents: readonly Agent[];
}

/** Projects each login choice with its observed usage meter, sign-in state and
 * currently live agents on that backend/provider. */
export function observeRecoveryChoices({
	choices,
	runningByLogin,
	nowSec,
	localMeters,
}: {
	choices: readonly AccountChoice[];
	runningByLogin: ReadonlyMap<string, readonly Agent[]>;
	nowSec: number;
	localMeters?: ReadonlyMap<string, AccountUsageMeter | null>;
}): RecoveryChoiceObservation[] {
	return choices.map((choice) => {
		const observedMeter = registeredLoginMeter(
			choice.reading?.usage ?? null,
			nowSec,
		);
		const meter = observedMeter ?? localMeters?.get(choice.id) ?? null;
		const tightest =
			tightestObservedLoginWindow(choice, nowSec) ?? tightestMeterWindow(meter);
		return {
			choice,
			meter,
			signedIn: choice.reading?.signedIn ?? null,
			tightest,
			runningAgents: runningByLogin.get(choice.id) ?? [],
		};
	});
}

interface RecoveryAlternative {
	readonly id: string;
	readonly name: string;
	readonly profile: RecoveryProfile;
	readonly usedPercent: number | null;
}

type AccountRecoveryRiskReason =
	| "disabled"
	| "source_unlisted"
	| "no_healthy_target";

export interface AccountRecoveryRisk {
	readonly id: string;
	readonly backendProfileId: string;
	readonly backendName: string;
	readonly provider: Provider;
	readonly loginKey: string;
	readonly loginName: string;
	readonly isDefaultLogin: boolean;
	/** Agents needing a person. Scheduled agents are counted separately. */
	readonly agents: readonly Agent[];
	readonly planned?: { count: number; firstAtMs: number };
	readonly usedPercent: number;
	readonly window: "5h" | "weekly";
	readonly resetsAtMs: number | null;
	readonly reason: AccountRecoveryRiskReason;
	/** Healthy registered alternative logins on the same backend and provider
	 * that are not yet protecting this login. */
	readonly alternatives: readonly RecoveryAlternative[];
	/** True when one click can add the exact missing account(s) and enable
	 * automatic recovery without guessing between multiple candidates. */
	readonly canQuickEnable: boolean;
	readonly quickEnableAccounts: readonly RecoveryAccount[];
	readonly policyRevision: number;
	readonly continueAfterReset: boolean;
	readonly groups?: RecoveryGroup[];
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

function profileForChoice(
	choiceId: string,
	snapshot: Pick<RecoverySettingsSnapshot, "profiles" | "policy">,
): RecoveryProfile | undefined {
	return (
		snapshot.profiles.find((entry) => entry.referenceId === choiceId) ??
		snapshot.policy?.accounts.find(
			(entry) => entry.profile.referenceId === choiceId,
		)?.profile
	);
}

/** Finds logins on `(backendProfileId, provider)` that have live agents, are
 * at or above `thresholdPercent` usage, and have no immediate failover.
 * Matches backend `ProviderRecoveryPolicyV1::shares`
 * rules: `ProviderDefault` is always shared when enabled; registered logins
 * require membership in `policy.accounts`. */
export function findAccountRecoveryRisks({
	backendProfileId,
	backendName,
	provider,
	snapshot,
	agents,
	displayStates,
	agentActivity,
	limitRecovery,
	localAccounts = [],
	localDefaultMeter = null,
	defaultLoginLabel,
	nowSec,
	thresholdPercent = RECOVERY_RISK_PERCENT,
}: {
	backendProfileId: string;
	backendName: string;
	provider: Provider;
	snapshot: RecoverySettingsSnapshot;
	agents: readonly Agent[];
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>;
	agentActivity: Readonly<Record<string, AgentActivity | undefined>>;
	limitRecovery?: AgentRecoveryFacts["limitRecovery"];
	localAccounts?: readonly AccountProfile[];
	localDefaultMeter?: AccountUsageMeter | null;
	defaultLoginLabel: string;
	nowSec: number;
	thresholdPercent?: number;
}): AccountRecoveryRisk[] {
	const { choices, choiceOf } = accountChoices({
		provider,
		profiles: snapshot.profiles,
		policy: snapshot.policy,
		accounts: localAccounts,
		readings: snapshot.logins,
		names: snapshot.names,
	});
	const running = liveAgentsByLogin({
		agents,
		displayStates,
		agentActivity,
		backendProfileId,
		provider,
		choiceOf,
	});
	if (running.totalLive === 0) return [];

	const observed = observeRecoveryChoices({
		choices,
		runningByLogin: running.byLogin,
		nowSec,
	});
	const policy = snapshot.policy;
	const allowedIds = new Set(
		(policy?.accounts ?? []).map((entry) =>
			choiceOf(entry.profile.referenceId),
		),
	);
	const isHealthyCandidate = (item: RecoveryChoiceObservation): boolean =>
		item.signedIn !== false &&
		(item.tightest === null || item.tightest.usedPercent < 100);

	const evaluate = ({
		loginKey,
		loginName,
		isDefaultLogin,
		sourceProfile,
		runningAgents,
		tightest,
	}: {
		loginKey: string;
		loginName: string;
		isDefaultLogin: boolean;
		sourceProfile: RecoveryProfile | undefined;
		runningAgents: readonly Agent[];
		tightest: TightestLoginWindow | null;
	}): AccountRecoveryRisk | undefined => {
		if (runningAgents.length === 0 || !tightest) return undefined;
		if (tightest.usedPercent < thresholdPercent) return undefined;

		const sourceShared = isDefaultLogin || allowedIds.has(loginKey);
		const healthyAllowedTargets = observed.filter(
			(item) =>
				item.choice.id !== loginKey &&
				allowedIds.has(item.choice.id) &&
				isHealthyCandidate(item),
		);
		if (policy?.enabled && sourceShared && healthyAllowedTargets.length > 0) {
			return undefined;
		}

		const reason: AccountRecoveryRiskReason = !policy?.enabled
			? "disabled"
			: !sourceShared
				? "source_unlisted"
				: "no_healthy_target";

		let affected = runningAgents;
		let planned: AccountRecoveryRisk["planned"];
		if (reason === "no_healthy_target") {
			const stopped: Agent[] = [];
			let reported = false;
			for (const agent of runningAgents) {
				const recovery = limitRecovery?.[agent.id]?.[backendProfileId];
				if (recovery === undefined) continue;
				reported = true;
				if (typeof recovery === "number") {
					planned = {
						count: (planned?.count ?? 0) + 1,
						firstAtMs: Math.min(planned?.firstAtMs ?? recovery, recovery),
					};
				} else if (
					recovery === "stopped" ||
					// Display state is keyed only by id. A duplicate needs a
					// limit reported by this server, even when the other is down.
					(displayStates[agent.id] === "limit" &&
						!agents.some((other) => other !== agent && other.id === agent.id))
				) {
					stopped.push(agent);
				}
			}
			if (!reported) return undefined;
			affected = stopped;
		}

		// Registered healthy alternatives on this backend (excluding the source).
		const alternatives: RecoveryAlternative[] = observed
			.filter(
				(item) =>
					item.choice.id !== loginKey &&
					isHealthyCandidate(item) &&
					profileForChoice(item.choice.id, snapshot) !== undefined,
			)
			.sort((a, b) => {
				const aPct = a.tightest?.usedPercent ?? Number.POSITIVE_INFINITY;
				const bPct = b.tightest?.usedPercent ?? Number.POSITIVE_INFINITY;
				return aPct - bPct;
			})
			.map((item) => ({
				id: item.choice.id,
				name: accountChoiceName(item.choice).name,
				profile: profileForChoice(item.choice.id, snapshot)!,
				usedPercent: item.tightest?.usedPercent ?? null,
			}));

		// Build the exact next `policy.accounts` for 1-click enablement:
		// keep existing allowed accounts, add the source login if it is a
		// registered login not yet listed (so `policy.shares(source)` holds),
		// and add the single healthy alternative when needed.
		const existingAccounts: RecoveryAccount[] = [...(policy?.accounts ?? [])];
		const existingIds = new Set(
			existingAccounts.map((entry) => choiceOf(entry.profile.referenceId)),
		);
		const quickEnableAccounts: RecoveryAccount[] = [...existingAccounts];
		if (!isDefaultLogin && sourceProfile && !existingIds.has(loginKey)) {
			quickEnableAccounts.push({ profile: sourceProfile, name: loginName });
			existingIds.add(loginKey);
		}
		const alreadyHasTarget = healthyAllowedTargets.length > 0;
		const singleAlternative =
			!alreadyHasTarget && alternatives.length === 1
				? alternatives[0]
				: undefined;
		if (singleAlternative && !existingIds.has(singleAlternative.id)) {
			quickEnableAccounts.push({
				profile: singleAlternative.profile,
				name: singleAlternative.name,
			});
			existingIds.add(singleAlternative.id);
		}
		const canQuickEnable =
			reason !== "no_healthy_target" &&
			(isDefaultLogin || sourceProfile !== undefined) &&
			(alreadyHasTarget || singleAlternative !== undefined) &&
			quickEnableAccounts.length > 0;

		return {
			id: `${backendProfileId}\0${provider}\0${loginKey}`,
			backendProfileId,
			backendName,
			provider,
			loginKey,
			loginName,
			isDefaultLogin,
			agents: affected,
			planned,
			usedPercent: tightest.usedPercent,
			window: tightest.window,
			resetsAtMs: tightest.resetsAtMs,
			reason,
			alternatives,
			canQuickEnable,
			quickEnableAccounts,
			policyRevision: policy?.revision ?? 0,
			continueAfterReset: policy?.continueAfterReset ?? false,
			...(policy?.groups ? { groups: policy.groups } : {}),
			routeAuthority: snapshot.routeAuthority,
		};
	};

	const risks: AccountRecoveryRisk[] = [];
	for (const item of observed) {
		const risk = evaluate({
			loginKey: item.choice.id,
			loginName: accountChoiceName(item.choice).name,
			isDefaultLogin: false,
			sourceProfile: profileForChoice(item.choice.id, snapshot),
			runningAgents: item.runningAgents,
			tightest: item.tightest,
		});
		if (risk) risks.push(risk);
	}
	if (running.defaultLoginAgents.length > 0 && localDefaultMeter) {
		const risk = evaluate({
			loginKey: DEFAULT_LOGIN_KEY,
			loginName: defaultLoginLabel,
			isDefaultLogin: true,
			sourceProfile: undefined,
			runningAgents: running.defaultLoginAgents,
			tightest: tightestMeterWindow(localDefaultMeter),
		});
		if (risk) risks.push(risk);
	}
	return risks.sort(
		(a, b) =>
			b.usedPercent - a.usedPercent || b.agents.length - a.agents.length,
	);
}

export interface BackendProviderRecoverySummary {
	readonly provider: Provider;
	readonly enabled: boolean;
	readonly allowedCount: number;
	readonly registeredCount: number;
	readonly liveAgentCount: number;
	/** True when live agents are running on this provider with recovery off or
	 * no allowed failover accounts configured. */
	readonly unprotected: boolean;
}

/** Per-provider recovery summary for one server row in Settings → Servers. */
export function summarizeBackendRecovery({
	providers,
	policies,
	registeredCounts,
	liveCounts,
}: {
	providers: readonly Provider[];
	policies: ReadonlyMap<Provider, RecoveryPolicy | null>;
	registeredCounts: ReadonlyMap<Provider, number>;
	liveCounts: ReadonlyMap<Provider, number>;
}): BackendProviderRecoverySummary[] {
	return providers.map((provider) => {
		const policy = policies.get(provider) ?? null;
		const enabled = policy?.enabled === true;
		const allowedCount = policy?.accounts.length ?? 0;
		const registeredCount = registeredCounts.get(provider) ?? 0;
		const liveAgentCount = liveCounts.get(provider) ?? 0;
		return {
			provider,
			enabled,
			allowedCount,
			registeredCount,
			liveAgentCount,
			unprotected: liveAgentCount > 0 && (!enabled || allowedCount === 0),
		};
	});
}
