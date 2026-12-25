/**
 * What a phone may know about one session's provider account (#287).
 *
 * # Why these read the selector's own sources
 *
 * The phone's account sheet is the desktop account selector seen from away:
 * the same pool (`agentAccountChoices`: this computer's accounts for the
 * session's provider, or the logins the remote backend running it
 * registered), the same current account (`agentCredentialReferenceId`), the
 * same queued switch, and the same usage meter (`providerAccountMeter`, or
 * what that backend observed of its logins), with the separate limits its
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
import {
	accountChoiceLabel,
	appAccountChoices,
} from "@/lib/agents/agentAccountChoices";
import { agentSshHostId } from "@/lib/agents/agentHostReferences";
import {
	agentCredentialReferenceId,
	pendingAccountSwitch,
} from "@/lib/agents/agentLaunchCredential";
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
	registeredLoginMeter,
	tightestSeparateLimit,
} from "@/lib/usage/accountUsageMeter";
import { separateLimitReading } from "@/lib/usage/usageMeter";
import {
	type AccountChoice,
	type AccountChoices,
	registeredLoginChoice,
} from "@/lib/agents/registeredLoginAccounts";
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

/** The pool's choice an ID names, as the selector finds it. */
function choiceIn(pool: AccountChoices, id: string | null | undefined) {
	return id
		? pool.choices.find((choice) => choice.id === pool.choiceOf(id))
		: undefined;
}

/** The account line a catalog entry carries, or nothing when the phone may
 * not switch it. `serverLogins`: the session's logins are a remote
 * backend's (`agentLoginBackendProfileId`). Its folders are its own, so
 * only the account with that very ID names one of them, as before; any
 * other keeps its ID on the line. */
export function sessionAccountSummary(
	agent: AccountAgent,
	accounts: readonly AccountProfile[],
	serverLogins = false,
): SessionAccountSummary | undefined {
	if (!sessionAccountSwitchable(agent)) return undefined;
	const pool = appAccountChoices(agent.provider, accounts);
	// A login this computer lists goes by its account's name. One it does not
	// list is still never the default: it goes by its registration's name
	// where its ID names a folder (#3901), else by its ID, as a server's
	// login does. Never by the desktop's words for an unnamed login: the
	// phone shows this label as sent, in this computer's language.
	const nameOf = (id: string) => {
		if (serverLogins)
			return pool.choices.find((choice) => choice.id === id)?.name ?? id;
		const listed = choiceIn(pool, id);
		if (listed) return listed.name;
		const registered = registeredLoginChoice(agent.provider, id);
		return registered.unnamed ? id : registered.name;
	};
	const id = agentCredentialReferenceId(agent);
	const pending = pendingAccountSwitch(agent);
	const pendingTarget = pending?.targetCredentialId ?? null;
	return {
		...(id ? { label: nameOf(id) } : {}),
		...(pending
			? { pending: pendingTarget === null ? {} : { label: nameOf(pendingTarget) } }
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

/** The selector's choices for this agent from its pool
 * (`agentAccountChoices`), with what was read about each account: a login
 * its backend observed reads as that backend saw it, any other as this
 * computer's usage reading. */
export function sessionAccountChoices(
	agent: AccountAgent,
	pool: AccountChoices,
	readings: SessionAccountReadings = UNREAD,
): SessionAccountChoiceReply[] {
	const { usage: report, nowSec } = readings;
	// The provider's own login is the default's row. A login the pool does
	// not list marks no row: unknown is not the default, so a press on the
	// default is a real switch, never "already current" (#3901).
	const reference = agentCredentialReferenceId(agent);
	const currentId =
		reference === undefined
			? null
			: (choiceIn(pool, reference)?.id ?? reference);
	const pendingTarget = pendingAccountSwitch(agent)?.targetCredentialId;
	const pendingId =
		pendingTarget === undefined
			? undefined
			: (choiceIn(pool, pendingTarget)?.id ?? pendingTarget);
	const ran = agentRanAccountIds(readings.agentRan);
	const choices: (Partial<Omit<AccountChoice, "id">> & {
		id: string | null;
	})[] = [{ id: null }, ...pool.choices];
	return choices.map((choice) => {
		const meter = choice.reading
			? registeredLoginMeter(choice.reading.usage, nowSec)
			: report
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
			...(choice.id !== null && choice.name !== undefined
				? // A phone that predates `unnamed` draws this label as it comes.
					{
						label: accountChoiceLabel({
							...choice,
							id: choice.id,
							name: choice.name,
						}),
					}
				: {}),
			...(choice.unnamed ? { unnamed: true as const } : {}),
			current: choice.id === currentId,
			pending: pendingId !== undefined && choice.id === pendingId,
			...wireUsage(meter),
			...(ran && choice.id !== null ? { agentRan: ran.has(choice.id) } : {}),
		};
	});
}
