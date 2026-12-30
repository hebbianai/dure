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
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentSshHostId } from "@/lib/agents/agentHostReferences";
import {
	agentCredentialReferenceId,
	loginPlainName,
} from "@/lib/agents/agentLaunchCredential";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import {
	supportsAccounts,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import type {
	SessionAccountChoiceReply,
	SessionAccountSeparateLimitReply,
	SessionAccountSignedOutReply,
} from "@/lib/hub/sessionAccountWire";
import type { SessionAccountSummary } from "@/lib/hub/sessionPresentation";
import type { UsageRecentReport } from "@/lib/ipc";
import type { ProjectAllowedAccountV1 } from "@/lib/ipc/dureProjectAccounts";
import {
	DEFAULT_ACCOUNT_ID,
	savedEntryMatchesAccount,
} from "@/lib/settings/projectAccountsModel";
import {
	type AccountUsageMeter,
	providerAccountMeter,
	registeredLoginMeter,
	limitsByGroup,
	separateLimitSummary,
} from "@/lib/usage/accountUsageMeter";
import { isCheckedProvider } from "@/lib/usage/accountUsageProfiles";
import {
	accountLoginUsage,
	SERVED_LOGINS,
} from "@/lib/usage/accountUsageSnapshots";
import type { SignedOutDetail } from "@/lib/usage/signedOutDetail";
import { separateLimitReading } from "@/lib/usage/usageMeter";
import type {
	AccountChoice,
	AccountChoices,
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
	| "atRest"
	| "pendingCredentialSwitch"
> & {
	readonly id?: string;
};

/** Deterministic short tag for one restricted project's allowed-account set,
 * so any edit to the set after a phone read the list is detected before
 * minting a manual-move permit (#4643 Step B). */
export function projectAccountsSetTag(input: {
	readonly projectId: string;
	readonly updatedAtMs?: number;
	readonly accounts: readonly ProjectAllowedAccountV1[];
}): string {
	const canonicalEntries = input.accounts
		.map(
			(entry) =>
				`${entry.providerId}\0${entry.accountId}\0${entry.providerIdentity ?? ""}`,
		)
		.sort()
		.join("\n");
	const payload = `${input.projectId}\0${input.updatedAtMs ?? ""}\0${canonicalEntries}`;
	let h1 = 0x811c9dc5;
	let h2 = 0x9e3779b1;
	for (let i = 0; i < payload.length; i++) {
		const code = payload.charCodeAt(i);
		h1 = Math.imul(h1 ^ code, 0x01000193) >>> 0;
		h2 = Math.imul(h2 ^ (code + i), 0x85ebca6b) >>> 0;
	}
	return `v1:${h1.toString(16).padStart(8, "0")}${h2.toString(16).padStart(8, "0")}`;
}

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

/** The account switch the phone shows as pending. The phone has no words
 * for a change that ended, and one a backend kept never applies once it
 * ended, so that one is no pending line. This app's own switch stays armed
 * after a try that failed. */
function pendingAccountTarget(
	agent: AccountAgent,
): { readonly id: string | null } | undefined {
	const change = agentWaitingChange(agent);
	return change?.owner === "backend" && change.cause !== undefined
		? undefined
		: change?.account;
}

/** The pool's choice an ID names, as the selector finds it. */
function choiceIn(pool: AccountChoices, id: string | null | undefined) {
	return id
		? pool.choices.find((choice) => choice.id === pool.choiceOf(id))
		: undefined;
}

/** The account line a catalog entry carries, or nothing when the phone may
 * not switch it. Its names are plain text (`loginPlainName`): the phone
 * shows a label as sent, in this computer's language, so an unnamed login
 * keeps its ID rather than a screen's words for it. `serverLogins`: the
 * session's logins are a remote backend's own (`agentUsesBackendLogins`). */
export function sessionAccountSummary(
	agent: AccountAgent,
	accounts: readonly AccountProfile[],
	serverLogins = false,
): SessionAccountSummary | undefined {
	if (!sessionAccountSwitchable(agent)) return undefined;
	const nameOf = (id: string) =>
		loginPlainName(agent.provider, id, accounts, serverLogins);
	const id = agentCredentialReferenceId(agent);
	const pending = pendingAccountTarget(agent);
	return {
		...(id ? { label: nameOf(id) } : {}),
		...(pending
			? { pending: pending.id === null ? {} : { label: nameOf(pending.id) } }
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
	// An account with no limit over every model shows the one limit that sums
	// it up, as the desktop's account menu does. Groups of models each send
	// theirs: this side does not say which group the agent's model is in, so
	// a full one stays in sight.
	const summary = separateLimitSummary(meter);
	const separateLimits = (
		summary && summary.group === undefined ? [summary] : limitsByGroup(meter)
	).map(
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
	/** Observed provider+org identity of the provider's system default login,
	 * when known from `provider_recovery.get`. */
	readonly defaultProviderIdentity?: string;
	/** The agent runs on another provider: none of these logins is its own. */
	readonly ofAnotherProvider?: boolean;
	/** The session's project's allowed account set, when restricted on the
	 * hosting backend. Unreadable records are omitted so no account is marked
	 * outside without knowing its set. */
	readonly projectAccounts?: {
		readonly projectId?: string;
		readonly projectName: string;
		readonly restricted: boolean;
		readonly accounts: readonly ProjectAllowedAccountV1[];
		/** The logins kept for other projects, also where this one has no set. */
		readonly keptLogins?: readonly ProjectAllowedAccountV1[];
		readonly setTag?: string;
		/** True when this main window can mint/sign a one-time permit for a
		 * confirmed phone switch outside the set (#4643 Step B). */
		readonly canConfirmOutsideProject?: boolean;
	} | null;
}

const UNREAD: SessionAccountReadings = {
	usage: null,
	nowSec: 0,
	agentRan: null,
};

function wireSignedOut(
	detail: SignedOutDetail | null | undefined,
): SessionAccountSignedOutReply {
	return {
		...(detail?.sinceMs != null ? { sinceMs: detail.sinceMs } : {}),
		...(detail?.lastSeen != null ? { lastSeen: detail.lastSeen } : {}),
	};
}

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
	const currentId = readings.ofAnotherProvider
		? undefined
		: reference === undefined
			? null
			: (choiceIn(pool, reference)?.id ?? reference);
	const pendingTarget = pendingAccountTarget(agent);
	const pendingId =
		pendingTarget === undefined
			? undefined
			: (choiceIn(pool, pendingTarget.id)?.id ?? pendingTarget.id);
	const ran = agentRanAccountIds(readings.agentRan);
	const choices: (Partial<Omit<AccountChoice, "id">> & {
		id: string | null;
	})[] = [{ id: null }, ...pool.choices];
	return choices.map((choice) => {
		const localLoginUsage =
			report && isCheckedProvider(agent.provider)
				? accountLoginUsage(SERVED_LOGINS[agent.provider](report), choice.id)
				: null;
		const meter = choice.reading?.usage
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
		const signedOut =
			choice.reading?.signedIn === false
				? wireSignedOut(choice.reading.signedOut ?? localLoginUsage?.signedOut)
				: // No registry reads the default login: this computer's last check
					// does. Only a move that would leave the agent there goes by it.
					readings.ofAnotherProvider && choice.id === null && localLoginUsage?.signedOut
					? wireSignedOut(localLoginUsage.signedOut)
					: undefined;
		const loginExpiresAtMs =
			!signedOut && choice.reading?.loginExpiresAtMs != null
				? choice.reading.loginExpiresAtMs
				: undefined;
		const restriction = readings.projectAccounts;
		let outsideProject: string | undefined;
		if (restriction?.restricted) {
			const candidateId = choice.id ?? DEFAULT_ACCOUNT_ID;
			const candidateIdentity =
				choice.id === null
					? readings.defaultProviderIdentity
					: choice.reading?.providerIdentity;
			const allowed = restriction.accounts.some((saved) =>
				savedEntryMatchesAccount(saved, {
					providerId: agent.provider,
					accountId: candidateId,
					label: choice.name ?? candidateId,
					...(candidateIdentity
						? { providerIdentity: candidateIdentity }
						: {}),
				}),
			);
			if (!allowed && restriction.projectName.trim()) {
				outsideProject = restriction.projectName.trim();
			}
		}
		const current = choice.id === currentId;
		const pending = pendingId !== undefined && choice.id === pendingId;
		// Only the computer can ask the question a kept account needs, so it is
		// marked without a confirmation. The agent's own account stays as it is.
		const kept =
			!current &&
			!pending &&
			restriction?.keptLogins?.some(
				(login) =>
					login.providerId === agent.provider &&
					(login.accountId === DEFAULT_ACCOUNT_ID
						? choice.id === null
						: pool.choiceOf(login.accountId) === choice.id),
			) === true;
		if (kept) outsideProject ??= restriction?.projectName.trim() || undefined;
		const outsideProjectConfirm =
			!kept &&
			outsideProject !== undefined &&
			restriction?.canConfirmOutsideProject === true &&
			agent.id &&
			restriction.projectId &&
			restriction.setTag
				? {
						agentId: agent.id,
						projectId: restriction.projectId,
						projectName: outsideProject,
						setTag: restriction.setTag,
					}
				: undefined;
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
			current,
			pending,
			...wireUsage(meter),
			...(ran && choice.id !== null ? { agentRan: ran.has(choice.id) } : {}),
			...(signedOut ? { signedOut } : {}),
			...(loginExpiresAtMs !== undefined ? { loginExpiresAtMs } : {}),
			...(outsideProject !== undefined ? { outsideProject } : {}),
			...(outsideProjectConfirm !== undefined
				? { outsideProjectConfirm }
				: {}),
		};
	});
}
