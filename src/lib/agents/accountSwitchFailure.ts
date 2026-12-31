// Why an account switch did not happen, in one sentence: the reason, what the
// person can do, and whether the agent still runs (#2046). It is worded once,
// where its facts are known, and travels as `<code>: <sentence>`, so the pane,
// its large window, a waiting switch and the phone all say the same.
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTargetBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { findTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { credentialAccountName } from "@/lib/agents/agentLaunchCredential";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	agentRuntimeRepair,
	presentAgentRuntimeRepair,
} from "@/lib/agents/agentRuntimeRepair";
import {
	accountCheckWords,
	parkedCheckWords,
	underWayWords,
} from "@/lib/agents/ownLoginCause";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { FOLDER_WAITING } from "@/lib/agents/startStepWords";
import { listOf, t } from "@/lib/i18n";
import {
	createDureAgentRuntimeClient,
	DureAgentRuntimeChangeInProgress,
	DureAgentRuntimeChangeRefusal,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import {
	DureBackendRequestError,
	dureBackendRefusedForGood,
} from "@/lib/ipc/dureBackend";
import { hostToolsSentence } from "@/lib/ssh/hostToolsFailure";
import { hmuxPaneConversationId } from "@/lib/terminal/terminalBinding";
import { formatBytes } from "@/lib/usage/systemResources";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";
import {
	type AccountFolderEntries,
	accountFolderEntries,
	OWN_ENTRY_CHECKS,
} from "../../../cli/lib/contracts/account-preparation-check.mjs";
import { ownLoginFailure } from "../../../cli/lib/contracts/agent-login-failures.mjs";
import {
	isSharingRefusal,
	SHARING_NOT_AGREED,
} from "../../../cli/lib/contracts/conversation-sharing-refusal.mjs";

/** The agent stopped for the switch, which then could not be finished. */
const PARKED = "agent_runtime_repair_required";
/** A switch the backend still drives after its error: at its first stage,
 * which another pick replaces, or past it. */
const UNDER_WAY = "account_switch_under_way";
const FINISHING = "account_switch_finishing";
const UNCONFIRMED = "account_switch_unconfirmed";
const ASKS_FOLDER = "account_move_asks_folder";
const MOVE_AT_LIMIT = "account_move_at_limit";
/** A switch kept because the agent's own login failed, and one whose account
 * folder is missing or whose account isn't added there, which the accounts
 * fix: the switcher offers them in place of trying again. Another login
 * failure has no such fix here (#2662). */
const LOGIN_FAILED = "account_switch_current_login_failed";
const LOGIN_MISSING = "account_switch_current_login_missing";
/** A switch kept because Codex found the login it switches to signed out,
 * or runs that login on another folder. A Codex Chat's switch asks Codex
 * about the new login before it stops anything (#2816); the agent's own
 * login fails with the same codes when the stop needs it, as Codex's own
 * login does, so only the backend's `reasonLogin` says which (#2662). The
 * switcher offers signing in beside the first. */
const TARGET_SIGNED_OUT = "account_switch_target_signed_out";
const TARGET_LOGIN = {
	codex_app_server_credential_unavailable: [
		TARGET_SIGNED_OUT,
		"agents.accountSwitch.targetSignedOut",
	],
	codex_app_server_credential_stale: [
		"account_switch_target_other_folder",
		"agents.accountSwitch.targetOtherFolder",
	],
} as const;
/** A switch kept on a session that the backend is still bringing back. */
const RECOVERING = "account_switch_session_recovering";
/** The backend predates sharing; the code `dure` uses for it too. */
const BACKEND_OUTDATED = "account_switch_backend_outdated";
/** The target account's folder already holds its own entries where Dure links
 * shared provider state (#2733, #3530): nothing stopped or switched, active
 * files stay intact, and the switcher offers another account or separate
 * sign-in. */
const FOLDER_IN_USE = "account_switch_folder_in_use";
const WORDED = new RegExp(`\\b(account_[a-z_]+|${PARKED}): (.+)$`, "s");

export class AccountSwitchFailure extends Error {
	constructor(
		readonly code: string,
		readonly sentence: string,
		/** The backend's refusal this words, when it is one: whether another
		 * try may get past it is its own (#2662). */
		readonly refusal?: DureBackendRequestError,
		/** Another usable account offered beside an occupied-folder refusal
		 * (#3530). */
		readonly alternative?: string,
	) {
		super(`${code}: ${sentence}`);
		this.name = "AccountSwitchFailure";
	}
}

/** Word conflicting own entries `{ names, more }` in the app's locale, naming
 * `account` when known and ending with "Nothing was changed." (#2733, #3530). */
function accountFolderConflictSentence(
	entries: AccountFolderEntries,
	account?: string,
): string {
	const { names, more } = entries;
	const listed = listOf(
		more
			? [...names, t("agents.accountSwitch.moreEntries", { count: more })]
			: names,
	);
	return unchanged(
		account
			? t("agents.accountSwitch.accountFolderNamed", {
					account,
					entries: listed,
				})
			: t("agents.accountSwitch.accountFolder", { entries: listed }),
	);
}

/** Build an occupied-folder failure from a backend refusal, carrying the
 * target account's display name and any backend-suggested alternative (#3530). */
function occupiedFolderFailure(
	entries: AccountFolderEntries,
	options?: {
		account?: string;
		refusal?: DureBackendRequestError;
		alternative?: string;
	},
): AccountSwitchFailure {
	return new AccountSwitchFailure(
		FOLDER_IN_USE,
		accountFolderConflictSentence(entries, options?.account),
		options?.refusal,
		options?.alternative,
	);
}

export function isOccupiedFolderFailure(failure: unknown): boolean {
	return (
		failureCode(failure) === FOLDER_IN_USE ||
		Boolean(accountFolderEntries(textOf(failure)))
	);
}

export function occupiedFolderAlternative(failure: unknown): string | undefined {
	if (failure instanceof AccountSwitchFailure && failure.alternative) {
		return failure.alternative;
	}
	if (
		failure &&
		typeof failure === "object" &&
		"details" in failure &&
		failure.details &&
		typeof failure.details === "object" &&
		"alternative" in failure.details &&
		typeof failure.details.alternative === "string" &&
		failure.details.alternative
	) {
		return failure.details.alternative;
	}
	return undefined;
}

/** Recovery action offered beside an occupied-folder refusal (#3530):
 * the backend's authoritative `details.alternative` (resolved only to its
 * display choice, never re-filtered against stale cached `blockedProfiles`).
 * Shared by Terminal, Work, and Chat switchers. */
export function occupiedFolderConflictOffer({
	failure,
	currentAccountId,
	targetAccountId,
	alternativeId,
	choiceOf,
}: {
	failure: string | undefined;
	currentAccountId: string | null | undefined;
	targetAccountId: string | null | undefined;
	alternativeId: string | undefined;
	choiceOf(id: string | null | undefined): AccountChoice | undefined;
}):
	| {
			readonly switchAlternative: { readonly id: string; readonly name: string };
	  }
	| undefined {
	if (!failure || !isOccupiedFolderFailure(failure)) return undefined;
	const preferred = alternativeId ? choiceOf(alternativeId) : undefined;
	const currentCanonical = currentAccountId
		? (choiceOf(currentAccountId)?.id ?? currentAccountId)
		: null;
	const targetCanonical = targetAccountId
		? (choiceOf(targetAccountId)?.id ?? targetAccountId)
		: null;
	const altChoice =
		preferred &&
		preferred.id !== currentCanonical &&
		preferred.id !== targetCanonical
			? preferred
			: undefined;
	if (!altChoice) return undefined;
	return {
		switchAlternative: {
			id: altChoice.id,
			name: accountChoiceLabel(altChoice),
		},
	};
}

/** A switch that would change an account nobody agreed to yet. */
export const sharingNotAgreed = () =>
	new AccountSwitchFailure(
		SHARING_NOT_AGREED,
		t("agents.accountSharing.notAgreed"),
	);

/** A switch by a backend that keeps each conversation on its account. */
export const sharingUnsupported = () =>
	new AccountSwitchFailure(
		BACKEND_OUTDATED,
		t("agents.accountSharing.unsupported"),
	);

function textOf(failure: unknown): string {
	return failure instanceof Error ? failure.message : String(failure);
}

/** The sentence of a failure this module worded, from the error or from its
 * text; a bare code, as a waiting switch may have kept, is worded as far as it
 * goes. A new account whose folder has entries of its own where Dure links
 * the shared ones names them and what to do, as a start does (#2733).
 * Undefined for any other failure. */
export function accountSwitchFailureSentence(
	failure: unknown,
	account?: string,
): string | undefined {
	if (failure instanceof AccountSwitchFailure) return failure.sentence;
	const text = textOf(failure);
	const tools = hostToolsSentence(text);
	if (tools) return tools;
	const worded = WORDED.exec(text);
	if (worded) return worded[2];
	if (text === PARKED) return stopped(t("agents.accountSwitch.unfinished"));
	const entries = accountFolderEntries(text);
	if (entries) return accountFolderConflictSentence(entries, account);
	return isSharingRefusal(text) ? unchanged(reason(text, {})) : undefined;
}

/** Whether a switch was refused because nobody agreed to share yet. */
export function isSharingNotAgreed(failure: unknown): boolean {
	const code =
		failure && typeof failure === "object" && "code" in failure
			? failure.code
			: WORDED.exec(textOf(failure))?.[1];
	return code === SHARING_NOT_AGREED;
}

/** Whether a switch stopped at a question to its person, nothing moved yet:
 * to share conversations between accounts, or to stop a busy Chat. */
export function switchAsksFirst(failure: unknown): boolean {
	return (
		isSharingNotAgreed(failure) ||
		(failure instanceof DureAgentRuntimeSourceActiveError &&
			failure.waitable &&
			failure.expectedSourceRevision !== undefined)
	);
}

/** Whether a switch is under way: not a failure to show as one, since it
 * finishes by itself (#2662). */
export function isSwitchUnderWay(failure: unknown): boolean {
	const code = failureCode(failure);
	return code === UNDER_WAY || code === FINISHING;
}

/** Whether a switch under way is still at the stage another pick replaces. */
export function isSwitchReplaceable(failure: unknown): boolean {
	return failureCode(failure) === UNDER_WAY;
}

export function isSwitchUnconfirmed(failure: unknown): boolean {
	return failureCode(failure) === UNCONFIRMED;
}

/** Whether a switch didn't fail, being under way or unconfirmed: its sentence
 * says which, and it is never shown as failed or asked again (#2662). */
export function isSwitchNotFailed(failure: unknown): boolean {
	return isSwitchUnderWay(failure) || isSwitchUnconfirmed(failure);
}

/** Whether a move waits for the person's answer about the folder (#2857). It
 * didn't fail, and may be asked for again once they said no. */
export function isMoveAsking(failure: unknown): boolean {
	return failureCode(failure) === ASKS_FOLDER;
}

/** The folder question that move waits for, as its backend names it. */
export function moveFolderQuestion(failure: unknown): string | undefined {
	const id = failure instanceof AccountSwitchFailure && isMoveAsking(failure) ? failure.refusal?.details?.operationId : undefined;
	return typeof id === "string" ? id : undefined;
}

/** Whether a move was kept because the other provider's login is still at its
 * limit, as the backend read it again (#2857). Nothing is wrong with it. */
export function isMoveAtLimit(failure: unknown): boolean {
	return failureCode(failure) === MOVE_AT_LIMIT;
}

/** Whether the same switch may work a moment later by itself: the agent or
 * its backend was busy, didn't answer in time or is still coming back. A login
 * that can't be used is not that, though the person may fix it. */
export function switchFailurePasses(failure: unknown): boolean {
	if (isSwitchRecovering(failure)) return true;
	const loginCannotBeUsed =
		/^account_switch_(target|current|folder)_/.test(failureCode(failure) ?? "") ||
		(failure instanceof DureBackendRequestError &&
			ownLoginFailure(failure.code) !== undefined) ||
		!!accountFolderEntries(textOf(failure));
	return !loginCannotBeUsed && switchMayWorkAgain(failure);
}

/** Whether another press of the same switch may get past its failure, also
 * once the person fixed what it names. The backend judges its own refusals;
 * a switch that didn't fail needs no other press. */
export function switchMayWorkAgain(failure: unknown): boolean {
	if (isSwitchNotFailed(failure)) return false;
	return !dureBackendRefusedForGood(
		failure instanceof AccountSwitchFailure
			? failure.refusal
			: failure instanceof DureAgentRuntimeSourceActiveError
				? failure.requestError
				: failure,
	);
}

function failureCode(failure: unknown): string | undefined {
	return failure instanceof AccountSwitchFailure
		? failure.code
		: WORDED.exec(textOf(failure))?.[1];
}

/** A switch kept because a login's account folder is missing or its
 * account isn't added there, as the switcher shows it beside the accounts,
 * which fix it: the same failure, its sentence ending at that fix rather
 * than at trying again. Undefined for any other failure (#2662). */
export function missingLoginFailure(failure: unknown): string | undefined {
	return failureCode(failure) === LOGIN_MISSING
		? `${LOGIN_MISSING}: ${unchanged(t("agents.accountSwitch.loginMissing"))}`
		: undefined;
}

/** A switch kept because the login it switches to, `account`'s, is signed
 * out, as the switcher shows it beside signing in to that account again: the
 * same failure, its sentence ending at the cause. Undefined for any other
 * failure (#2662). */
export function targetSignedOutFailure(
	failure: unknown,
	account: string,
): string | undefined {
	return isTargetSignedOut(failure)
		? `${TARGET_SIGNED_OUT}: ${t("agents.accountSwitch.targetSignedOutCause", { account })}`
		: undefined;
}

/** Whether a switch was kept because the login it switches to is signed
 * out (#2662). */
export function isTargetSignedOut(failure: unknown): boolean {
	return failureCode(failure) === TARGET_SIGNED_OUT;
}

/** Whether a switch was kept because Dure is still bringing the session
 * back: its sentence says so and what to do, whole, so a surface that adds
 * its own "couldn't switch" says the outcome twice (#2662). */
export function isSwitchRecovering(failure: unknown): boolean {
	return failureCode(failure) === RECOVERING;
}

/** Whether the agent stopped for a switch that then was not finished. */
export function isParkedSwitch(failure: unknown): boolean {
	return failure instanceof AccountSwitchFailure
		? failure.code === PARKED
		: WORDED.exec(textOf(failure))?.[1] === PARKED;
}

/** The account a switch was to move to, as the app names it. */
const accountName = (targetCredentialId: string | null): string =>
	credentialAccountName(targetCredentialId, useStore.getState().accounts);

const unchanged = (why: string) =>
	t("agents.accountSwitch.unchanged", { reason: why });
const stopped = (why: string) =>
	t("agents.accountSwitch.stopped", { reason: why });

interface RefusalFacts {
	readonly details?: Record<string, unknown>;
	/** The account the agent was to move to, as the app names it. */
	readonly account?: string;
	/** Who has the conversation of that ID: the agent itself, or another. */
	holderOf?(conversationId: string): "self" | string | undefined;
}

const bytes = (value: unknown) =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0
		? formatBytes(value)
		: undefined;

function reason(code: string, { details, account, holderOf }: RefusalFacts) {
	switch (code) {
		case SHARING_NOT_AGREED:
			return t("agents.accountSharing.notAgreed");
		case "account_conversations_no_space": {
			const needed = bytes(details?.neededBytes);
			const free = bytes(details?.freeBytes);
			return needed && free
				? t("agents.accountSharing.failed.noSpace", { needed, free })
				: t("agents.accountSharing.failed.noSpaceUnmeasured");
		}
		case "account_conversations_conflict": {
			const target = account ?? t("agents.accountSharing.thatAccount");
			const id = details?.conversationId;
			const holder = typeof id === "string" ? holderOf?.(id) : undefined;
			if (holder === "self") {
				return t("agents.accountSharing.failed.conflictThis", {
					account: target,
				});
			}
			return holder
				? t("agents.accountSharing.failed.conflictNamed", {
						name: holder,
						account: target,
					})
				: t("agents.accountSharing.failed.conflictOther", { account: target });
		}
		case "account_conversations_in_use":
		case "account_conversation_still_open":
			return t("agents.accountSharing.failed.inUse");
		case "account_conversations_other_disk":
		case "account_conversations_unsupported":
			return t("agents.accountSharing.failed.disk");
		case "account_conversation_missing":
			return t("agents.accountSharing.failed.missing");
		default:
			return t("agents.accountSharing.failed.other", { code });
	}
}

/** Words a switch the agent's state refused, when waiting won't help: the
 * agent reported nothing since it started, as Antigravity after a restart, so
 * nothing would tell when it is idle; its own account failed, so the stop the
 * switch needed kept it on that account (#2662); when the switch to
 * `targetCredentialId` is named, Codex found that login signed out or on
 * another folder, as the backend says, or Dure is still bringing the session
 * back, so it can be chosen again once the session runs (#2662); or another
 * session has its
 * conversation open, which only one session may write, so the switch kept it
 * running (#2880). Another refusal is returned as it is. */
export function unqueuedSwitchFailure(
	error: DureAgentRuntimeSourceActiveError,
	targetCredentialId?: string | null,
): Error {
	const reasonCode = error.requestError.details?.reasonCode;
	if (reasonCode === "agent_state_unavailable") {
		return new AccountSwitchFailure(
			"account_switch_state_unknown",
			unchanged(t("agents.accountSwitch.stateUnknown")),
		);
	}
	if (error.writerHeld) {
		return new AccountSwitchFailure(
			"account_switch_conversation_held",
			error.message,
		);
	}
	if (
		reasonCode === "managed_provider_recovery_pending" &&
		targetCredentialId !== undefined
	) {
		return new AccountSwitchFailure(
			RECOVERING,
			t("agents.accountSwitch.recovering", {
				account: accountName(targetCredentialId),
			}),
		);
	}
	const target =
		targetCredentialId !== undefined && error.keptForTargetLogin
			? Object.entries(TARGET_LOGIN).find(([code]) => code === reasonCode)?.[1]
			: undefined;
	if (target) {
		// What was left unchanged joins the cause, so the fix comes last.
		const [code, key] = target;
		return new AccountSwitchFailure(
			code,
			t(key, { account: accountName(targetCredentialId ?? null) }),
		);
	}
	const login = error.loginFailure;
	const code =
		reasonCode === "managed_provider_credential_unavailable"
			? LOGIN_MISSING
			: LOGIN_FAILED;
	return login ? new AccountSwitchFailure(code, unchanged(login)) : error;
}

/** Who has a conversation, by the name the app shows for it. */
function holderIn(agents: readonly Agent[], agent: Agent | undefined) {
	const conversationOf = (one: Agent) =>
		hmuxPaneConversationId(one.runtimeBinding) ?? one.conversationId;
	return (conversationId: string): string | undefined => {
		if (agent && conversationOf(agent) === conversationId) return "self";
		const holder = agents.find(
			(other) =>
				other.provider === agent?.provider &&
				conversationOf(other) === conversationId,
		);
		return holder && agentDisplayName(holder);
	};
}

/** Why an agent didn't go on with another provider, for what only such a move
 * meets (#2857): a folder the person hasn't let that provider trust yet, a
 * login still at its limit and, in
 * a terminal, text the person hasn't sent, and a conversation Dure can't read.
 * Undefined for any other error, which is a switch's. */
export function providerMoveFailure(
	agent: Agent,
	targetProviderId: Provider,
	error: unknown,
): AccountSwitchFailure | undefined {
	const refusal = error instanceof DureAgentRuntimeSourceActiveError ? error.requestError : error;
	if (!(refusal instanceof DureBackendRequestError)) return undefined;
	const words = {
		name: agentDisplayName(agent),
		from: PROVIDERS[agent.provider].label,
		to: PROVIDERS[targetProviderId].label,
	};
	if (refusal.code === FOLDER_WAITING)
		return new AccountSwitchFailure(ASKS_FOLDER, t("agents.move.asksFolder", words), refusal);
	if (refusal.code === "agent_runtime_wake_at_limit")
		return new AccountSwitchFailure(MOVE_AT_LIMIT, t("agents.move.atLimit", words), refusal);
	if (agent.runtimeBinding?.runtime !== "hmux_managed_v1") return undefined;
	if (refusal.details?.reasonCode === "controller_input_pending")
		return new AccountSwitchFailure("account_move_unsent_text", t("agents.move.unsentText", words), refusal);
	if (refusal.code !== "agent_runtime_provider_conversation_unavailable") return undefined;
	// An agent that waits for its limit's reset has a line that says when it
	// goes on, and with it that it stays.
	const waits = useAgentAttention.getState().recoveryWaits[agent.id] !== undefined;
	const why = t("agents.move.conversationUnread", words);
	return new AccountSwitchFailure(
		"account_move_conversation_unread",
		waits ? why : `${why} ${t("agents.move.stays", words)}`,
		refusal,
	);
}

/** Words a switch the backend refused or could not finish. Whether the agent
 * still runs comes from the backend itself: a switch asked again for an agent
 * that already stopped is refused like any other, and it stays stopped. Every
 * other failure is returned as it is. */
export async function accountSwitchFailure(
	agentId: string,
	targetCredentialId: string | null,
	error: unknown,
	client: typeof createDureAgentRuntimeClient = createDureAgentRuntimeClient,
	backendProfileId?: string,
): Promise<unknown> {
	// A switch the backend still drives after its error neither changed
	// nothing nor needs another try (#2662).
	const pending =
		error instanceof DureBackendRequestError &&
		!(error instanceof DureAgentRuntimeChangeRefusal)
			? underWayWords(error)
			: undefined;
	if (pending && error instanceof DureBackendRequestError)
		return new AccountSwitchFailure(
			error instanceof DureAgentRuntimeChangeInProgress &&
				error.stage !== undefined &&
				error.stage !== "admitted"
				? FINISHING
				: UNDER_WAY,
			t("agents.accountSwitch.underWay", {
				account: accountName(targetCredentialId),
				pending,
			}),
			error,
		);
	if (
		error instanceof DureAgentRuntimeChangeInProgress &&
		error.outcome === "unconfirmed"
	)
		return new AccountSwitchFailure(
			UNCONFIRMED,
			t("agents.accountSwitch.unconfirmed", {
				account: accountName(targetCredentialId),
			}),
			error,
		);
	// The login the switch would start on can't be used, also read anew, and
	// nothing changed, as the read after the refusal found (#2662). The check
	// of the new account's folder it failed, which the backend names beside
	// the code, says why and what fixes it. A refusal that lists the folder's
	// own entries keeps them, for their words or the new-account dialog.
	if (error instanceof DureAgentRuntimeChangeRefusal) {
		const failure = ownLoginFailure(error.code);
		const check = error.details?.reasonCheck;
		const alternative =
			typeof error.details?.alternative === "string" &&
			error.details.alternative
				? error.details.alternative
				: undefined;
		if (
			failure === "managed_provider_credential_unavailable" &&
			(OWN_ENTRY_CHECKS.includes(check as (typeof OWN_ENTRY_CHECKS)[number]) ||
				accountFolderEntries(error.message))
		) {
			const entries = accountFolderEntries(error.message);
			return entries
				? occupiedFolderFailure(entries, {
						account: accountName(targetCredentialId),
						refusal: error,
						alternative,
					})
				: new AccountSwitchFailure(
						FOLDER_IN_USE,
						t("agents.accountSwitch.targetCheck", {
							account: accountName(targetCredentialId),
							check: accountCheckWords(check) ?? t("agents.accountCheck.ownEntries"),
						}),
						error,
						alternative,
					);
		}
		const words =
			failure === "managed_provider_credential_unavailable" &&
			!OWN_ENTRY_CHECKS.includes(check as (typeof OWN_ENTRY_CHECKS)[number])
				? accountCheckWords(check)
				: undefined;
		if (words)
			return new AccountSwitchFailure(
				"account_switch_target_login_failed",
				// What was left unchanged joins the cause, so the fix comes last.
				t("agents.accountSwitch.targetCheck", {
					account: accountName(targetCredentialId),
					check: words,
				}),
				error,
			);
		if (failure && error.message === error.code)
			return new AccountSwitchFailure(
				"account_switch_target_login_failed",
				unchanged(t("agents.chat.runtimeRepair.signInCause")),
				error,
			);
	}
	if (
		!(error instanceof DureBackendRequestError) ||
		!(error.code === PARKED || isSharingRefusal(error.code))
	) {
		return error;
	}
	const { agents, projects } = useStore.getState();
	const agent = findTargetAgent({ agentId, backendProfileId });
	const profileId =
		agent &&
		agentRuntimeTransitionBackendProfileId(
			agent,
			projects.find(({ id }) => id === agent.projectId),
		);
	const repair = profileId
		? await client({ profileId })
				.inspect(agentId)
				.then(agentRuntimeRepair, () => undefined)
		: undefined;
	const code = error.code === PARKED ? repair?.providerCode : error.code;
	const why =
		code && isSharingRefusal(code)
			? reason(code, {
					details: error.details,
					account: accountName(targetCredentialId),
					holderOf: holderIn(
						agents.filter((other) => agentTargetBackendProfileId(other, projects) === profileId),
						agent,
					),
				})
			: (repair?.check &&
					parkedCheckWords(repair.check, {
						account: accountName(targetCredentialId),
						next: "switch",
					})) ||
				t(
					repair &&
						presentAgentRuntimeRepair(repair, { steps: [], resuming: false })
							.cause === "sign_in"
						? "agents.chat.runtimeRepair.signInCause"
						: "agents.accountSwitch.unfinished",
				);
	return repair || error.code === PARKED
		? new AccountSwitchFailure(PARKED, stopped(why))
		: new AccountSwitchFailure(error.code, unchanged(why));
}
