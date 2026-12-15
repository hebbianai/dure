/**
 * What a phone may know about one session's provider account (#287).
 *
 * # Why these read the selector's own sources
 *
 * The phone's account sheet is the desktop account selector seen from away:
 * the same pool (`accounts` for the session's provider), the same current
 * account (`agentCredentialReferenceId`), the same queued switch, and the
 * same usage meter (`providerAccountMeter`), with the separate limits its
 * account rows list (a model's own weekly window). Deriving any of them again
 * here would let the two screens disagree about which account a session is
 * on, or which one still has room.
 *
 * Whether an Agent ran on each account is the fact the desktop account list
 * draws (`accountsWithoutAgentRuns`), read from the backend that hosts this
 * session, where a switch registers the account it moves to.
 *
 * # What never crosses
 *
 * Profile directories, credential files and tokens. Only ids needed to
 * select, the names the selector shows, usage numbers, the provider's names
 * for its separate limits and whether an Agent ran.
 */

import { agentRanAccountIds } from "@/lib/agents/accountAgentRuns";
import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import { agentSshHostId } from "@/lib/agents/agentHostReferences";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import {
	supportsAccounts,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import type {
	SessionAccountChoiceReply,
	SessionAccountSeparateLimitReply,
} from "@/lib/hub/sessionAccountWire";
import type { SessionAccountSummary } from "@/lib/hub/sessionPresentation";
import type { UsageRecentReport } from "@/lib/ipc";
import {
	type AccountUsageMeter,
	providerAccountMeter,
	tightestSeparateLimit,
} from "@/lib/usage/accountUsageMeter";
import { separateLimitReading } from "@/lib/usage/usageMeter";
import type { AccountProfile, Agent } from "@/types";

type AccountAgent = Pick<
	Agent,
	| "provider"
	| "projectId"
	| "runtimeBinding"
	| "executionProfile"
	| "credentialId"
	| "accountId"
	| "pendingCredentialSwitch"
>;

/**
 * Whether the selector's transition can run for this agent at all.
 *
 * The same two routes `requestAgentCredentialTransition` takes — a structured
 * runtime, or a managed Hmux session — so the phone is never offered a switch
 * that transition would refuse outright.
 */
export function sessionAccountSwitchable(agent: AccountAgent): boolean {
	if (!supportsAccounts(agent.provider)) return false;
	return (
		supportsStructuredChat(agent.provider) ||
		agent.runtimeBinding?.runtime === "hmux_managed_v1"
	);
}

/** Usage is observed on this computer only; an SSH session's account limits
 * are the other host's, and the selector shows none for it either. */
export function sessionAccountUsageObservable(
	agent: AccountAgent,
	projects: Parameters<typeof agentSshHostId>[1],
): boolean {
	return agentSshHostId(agent, projects) === undefined;
}

/** The queued switch the selector draws, if any. A launch-settings change that
 * keeps the current account is not an account switch. */
function pendingAccountSwitch(agent: AccountAgent) {
	const pending = agent.pendingCredentialSwitch;
	if (agent.runtimeBinding?.runtime !== "hmux_managed_v1" || !pending) {
		return undefined;
	}
	return !pending.targetLaunchSelection ||
		pending.targetCredentialId !== pending.sourceCredentialId
		? pending
		: undefined;
}

function poolFor(agent: AccountAgent, accounts: readonly AccountProfile[]) {
	return accounts.filter((account) => account.provider === agent.provider);
}

/** The selector's current account: a reference outside the pool reads as the
 * default, exactly as the toolbar draws it. */
function currentAccount(agent: AccountAgent, pool: readonly AccountProfile[]) {
	const id = agentCredentialReferenceId(agent);
	return id ? pool.find((account) => account.id === id) : undefined;
}

/** The account line a catalog entry carries, or nothing when the phone may not switch it. */
export function sessionAccountSummary(
	agent: AccountAgent,
	accounts: readonly AccountProfile[],
): SessionAccountSummary | undefined {
	if (!sessionAccountSwitchable(agent)) return undefined;
	const pool = poolFor(agent, accounts);
	const current = currentAccount(agent, pool);
	const pending = pendingAccountSwitch(agent);
	const pendingTarget = pending?.targetCredentialId ?? null;
	return {
		...(current ? { label: current.name } : {}),
		...(pending
			? {
					pending:
						pendingTarget === null
							? {}
							: {
									label:
										pool.find((account) => account.id === pendingTarget)
											?.name ?? pendingTarget,
								},
				}
			: {}),
	};
}

const WIRE_WINDOW = { "5h": "five_hour", weekly: "weekly" } as const;

/** The meter's general reading and its separate limits in the hub's words:
 * the numbers the desktop's account rows draw, without their wording. */
function wireUsage(
	meter: AccountUsageMeter | null,
): Pick<SessionAccountChoiceReply, "usage" | "separateLimits"> {
	if (!meter) return {};
	// An account with no limit over every model shows its tightest quota
	// alone, as the desktop's account menu does.
	const tightest = tightestSeparateLimit(meter);
	const separateLimits = (tightest ? [tightest] : meter.separate).map(
		(limit): SessionAccountSeparateLimitReply => {
			const reading = separateLimitReading(limit);
			return {
				...(reading.limitName ? { name: reading.limitName } : {}),
				usedPercent: reading.pct,
				...(reading.window ? { window: WIRE_WINDOW[reading.window] } : {}),
				...(reading.resetLabel ? { resetsIn: reading.resetLabel } : {}),
			};
		},
	);
	return {
		...(meter.pct != null && meter.window
			? {
					usage: {
						usedPercent: meter.pct,
						window: WIRE_WINDOW[meter.window],
						...(meter.resetLabel ? { resetsIn: meter.resetLabel } : {}),
					},
				}
			: {}),
		...(separateLimits.length > 0 ? { separateLimits } : {}),
	};
}

/** What this computer read about the session's accounts. Each reading is
 * advisory: null leaves it out of the choices rather than guessing. */
export interface SessionAccountReadings {
	/** The shared usage snapshot, or null when it is not read — for a session
	 * on another host, whose usage this computer does not observe, the same
	 * way the desktop selector shows no usage there. */
	readonly usage: UsageRecentReport | null;
	readonly nowSec: number;
	/** The logins the backend hosting the session ran an Agent on
	 * (`provider_recovery.get`'s `agentRan`), or null when it was not asked
	 * or did not say. */
	readonly agentRan: readonly RecoveryProfile[] | null;
}

const UNREAD: SessionAccountReadings = {
	usage: null,
	nowSec: 0,
	agentRan: null,
};

/** The selector's choices for this agent, with what this computer read
 * about each account. */
export function sessionAccountChoices(
	agent: AccountAgent,
	accounts: readonly AccountProfile[],
	readings: SessionAccountReadings = UNREAD,
): SessionAccountChoiceReply[] {
	const { usage: report, nowSec } = readings;
	const pool = poolFor(agent, accounts);
	const currentId = currentAccount(agent, pool)?.id ?? null;
	const pendingId = pendingAccountSwitch(agent)?.targetCredentialId;
	const ran = agentRanAccountIds(readings.agentRan);
	const choices: { id: string | null; name?: string; dir?: string }[] = [
		{ id: null },
		...pool.map((account) => ({
			id: account.id,
			name: account.name,
			dir: account.dir,
		})),
	];
	return choices.map((choice) => {
		const meter = report
			? providerAccountMeter(
					agent.provider,
					report,
					choice.id ?? undefined,
					choice.dir,
					nowSec,
				)
			: null;
		return {
			accountId: choice.id,
			...(choice.name !== undefined ? { label: choice.name } : {}),
			current: choice.id === currentId,
			pending: pendingId !== undefined && choice.id === pendingId,
			...wireUsage(meter),
			...(ran && choice.id !== null ? { agentRan: ran.has(choice.id) } : {}),
		};
	});
}
