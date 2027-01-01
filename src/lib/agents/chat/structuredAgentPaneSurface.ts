/** The Chat Agent pane's own state and actions, as one surface the pane and
 * its Agent's large window both render. The pane owns every value here: its
 * session lease, account and View switches, usage-limit handoff, new
 * conversation and failures. The presentation is plain JSON so a large window
 * can mirror it, and every command runs on the pane's own handlers. */

import {
	isRecoveryHold,
	type RecoveryHold,
	type RecoveryMove,
} from "@/lib/agents/accountRecoveryContract";
import {
	AGENT_RUNTIME_REPAIR_CAUSES,
	AGENT_RUNTIME_REPAIR_CHANGES,
	AGENT_RUNTIME_REPAIR_STEPS,
	type AgentRuntimeRepairPresentationV1,
} from "@/lib/agents/agentRuntimeRepair";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import {
	type DureAgentRuntimeSourceStopPolicyV1,
	type DureAgentRuntimeTransitionRefusalV1,
	parseAgentRuntimeTransitionRefusal,
} from "@/lib/ipc/dureAgentRuntime";
import {
	hasOnlyKeys,
	nonNegativeInteger,
	asRecord as record,
	safeOpaqueId,
} from "@/lib/payloadGuards";
import type { ModelGroups } from "@/lib/usage/registeredLoginUsage";
import type { Provider } from "@/types";
import { preparationCheck } from "../../../../cli/lib/contracts/agent-login-failures.mjs";
import { isConversationAgent } from "../../../../cli/lib/contracts/conversation-writer-reasons.mjs";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";

import { t } from "@/lib/i18n";

const TEXT_LIMIT = 4_096;
const ID_LIMIT = 512;

/** The failed turn's credential recoveries the pane offers. */
interface StructuredAgentPaneRecoveryV1 {
	/** The account the handoff policy chose from fresh usage, by name. */
	readonly switchAccountTarget: string | null;
	/** The account ID for `switchAccountTarget`, when a manual-move
	 * confirmation outside a project's accounts needs it (#4643). */
	readonly switchAccountTargetId?: string;
	/** The button that signs the Agent's login in again, in words that name it
	 * and its computer when that is another one; null when the pane can't. */
	readonly signIn: string | null;
	/** The login's folder on its remote backend, when it signs in there in the
	 * dialog of the surface that asks; null when the pane runs the sign-in. */
	readonly signInDirectory: string | null;
	/** The failure was already answered by a move to another account. */
	readonly answered: boolean;
	/** The limit that stopped the latest failed turn (#4493). */
	readonly limit?: FailureLimit;
	/** The backend continues the failed turn at this Unix millisecond, once
	 * the provider's limit has reset. */
	readonly continuesAtMs: number | null;
	/** The other provider it goes on with then (#2857). */
	readonly continuesOn?: Provider;
	/** Why recovery keeps the conversation on its own account instead of
	 * moving it, and that account's name. */
	readonly held: StructuredAgentPaneRecoveryHeld | null;
	/** Every account move recovery made for the conversation, on the failed
	 * item it answered, oldest first. */
	readonly moves: readonly StructuredAgentPaneMoveV1[];
	/** Another provider the failed turn can go on with, as the same agent,
	 * once no account of its own has room (#2857); `moving` while the
	 * person's press is out. */
	readonly goOnWith: {
		readonly provider: Provider;
		/** The login's name, once another couldn't take the agent. */
		readonly account?: string;
		readonly moving: boolean;
		readonly accountId?: string;
		readonly accountName?: string;
	} | null;
	/** A model with room on the same login, by name, that the failed turn can
	 * go on with (#4621); `failed` is what the last press came to. */
	readonly goOnWithModel?: {
		readonly name: string;
		readonly moving: boolean;
		/** It changes later, and after what. */
		readonly waits?: string;
		readonly failed?: string;
	};
	/** Why the person's press didn't move the agent, in words, and where to.
	 * Not `failed` while the move may still go ahead: under way, or not learnt
	 * in time (#2662). */
	readonly moveFailure: {
		readonly provider: Provider;
		readonly reason: string;
		readonly failed: boolean;
	} | null;
}

/** Why recovery keeps a conversation on its own account, that account's name,
 * and an optional one-line detail naming refused targets or group accounts. */
export interface StructuredAgentPaneRecoveryHeld {
	readonly reason: RecoveryHold;
	readonly account: string;
	readonly detail?: string;
	/** Project display name and identity for `project_accounts` holds (#4643). */
	readonly project?: string;
	readonly projectId?: string;
	readonly profileId?: string;
}

/** One side of a move: the account's name and its organization's, null
 * when the provider does not report one. */
export interface StructuredAgentPaneMoveSideV1 {
	readonly account: string;
	readonly organization: string | null;
}

export interface StructuredAgentPaneMoveV1 {
	readonly failureItemId: string;
	readonly from: StructuredAgentPaneMoveSideV1;
	readonly to: StructuredAgentPaneMoveSideV1;
	/** The organization both accounts belong to, by its provider's id, so the
	 * move names it once; null when they differ or one is not known. */
	readonly sharedOrganization: string | null;
}

/** A Chat's moves for its presentation: each on the failed item it
 * answered, each side named by its account and organization, and the
 * organization both share named once. */
export function structuredAgentPaneMoves(
	moves: readonly RecoveryMove[] | undefined,
): StructuredAgentPaneMoveV1[] {
	const shown = (organization: RecoveryMove["from"]["organization"]) =>
		organization ? (organization.name ?? organization.id) : null;
	return (moves ?? []).flatMap((move) => {
		if (!move.failureItemId) return [];
		// Shared by id, not by name: two organizations may share a name, and a
		// move between them is the one the line must show.
		const shared =
			move.from.organization &&
			move.from.organization.id === move.to.organization?.id
				? shown(move.from.organization)
				: null;
		return [
			{
				failureItemId: move.failureItemId,
				from: {
					account: move.from.name,
					organization: shown(move.from.organization),
				},
				to: {
					account: move.to.name,
					organization: shown(move.to.organization),
				},
				sharedOrganization: shared,
			},
		];
	});
}

/** The most moves a presentation carries, as the backend lists them. */
const MOVES_LIMIT = 20;

export interface StructuredAgentPanePresentationV1 {
	readonly schemaVersion: 1;
	/** The composer's lock: an account, View or project move is in flight. */
	readonly inputLocked: boolean;
	/** The account switcher's and project move's disabled predicate. */
	readonly accountMovesLocked: boolean;
	readonly accountBusy: boolean;
	readonly accountFailure: string | null;
	/** The account a switch the backend already admitted waits to start
	 * on, while `accountFailure` says it is under way (#2662). */
	readonly waitingAccountId?: string | null;
	/** Whether choosing the account the agent still runs on keeps it and
	 * ends that switch, or its backend needs an update for that (#3836). */
	readonly waitingKeepsCurrent?: boolean;
	/** The account a switch that `accountFailure` says failed was moving
	 * to; null for the provider's own login (#2662). */
	readonly failedAccountId?: string | null;
	/** The backend-suggested alternative account carried on an occupied-folder
	 * refusal (`details.alternative`, #3530). */
	readonly failedAlternativeAccountId?: string;
	readonly runtimeSwitchLocked: boolean;
	/** A View switch the pane runs is in flight. */
	readonly runtimeSwitchBusy: boolean;
	/** The pane's "new conversation" is available; `/clear` runs it. */
	readonly newConversation: boolean;
	/** A conversation-history or new-conversation failure on screen. */
	readonly conversationFailure: string | null;
	/** Null when the provider has no accounts to recover with. */
	readonly recovery: StructuredAgentPaneRecoveryV1 | null;
	/** Null unless a runtime change left the session not running. */
	readonly runtimeRepair: AgentRuntimeRepairPresentationV1 | null;
}

export type StructuredAgentPaneCommand =
	| { readonly kind: "switch_account"; readonly accountId: string | null }
	| {
			readonly kind: "switch_to_terminal";
			readonly sourceStopPolicy: DureAgentRuntimeSourceStopPolicyV1;
			readonly expectedSourceRevision?: number;
	  }
	| { readonly kind: "new_conversation" }
	| { readonly kind: "dismiss_conversation_failure" }
	| { readonly kind: "recovery_switch_account" }
	| { readonly kind: "recovery_move_provider" }
	| { readonly kind: "recovery_go_on_with_model" }
	| { readonly kind: "sign_in" }
	/** The Agent's login was signed in again on its backend, in the dialog of
	 * the surface that says so. */
	| { readonly kind: "signed_in" }
	| { readonly kind: "open_conversation_holder"; readonly holderId: string }
	| { readonly kind: "remove_superseded_agent"; readonly holderId: string }
	| { readonly kind: "resume_runtime_repair" };

/** What a command reports back instead of throwing: a refused View switch
 * keeps its backend refusal, so the requesting surface can offer to replace
 * an active source exactly as the pane's own control does. */
export type StructuredAgentPaneCommandOutcome = {
	readonly kind: "runtime_transition_refused";
	readonly refusal: DureAgentRuntimeTransitionRefusalV1;
};

export interface StructuredAgentPaneSurface {
	readonly presentation: StructuredAgentPanePresentationV1;
	run(
		command: StructuredAgentPaneCommand,
	): Promise<StructuredAgentPaneCommandOutcome | undefined>;
}

/** A command the pane does not offer right now (its control is disabled or
 * hidden there too). It started nothing. */
export class StructuredAgentPaneRefusal extends Error {
	readonly code = "client_chat_pane_action_unavailable";
	readonly submitted = false;
	constructor() {
		super(t("common.unavailable"));
	}
}

/** What a surface shows before the pane's presentation arrives: nothing
 * offered and every move locked. */
export const STRUCTURED_AGENT_PANE_UNAVAILABLE: StructuredAgentPanePresentationV1 =
	{
		schemaVersion: 1,
		inputLocked: true,
		accountMovesLocked: true,
		accountBusy: false,
		accountFailure: null,
		runtimeSwitchLocked: true,
		runtimeSwitchBusy: false,
		newConversation: false,
		conversationFailure: null,
		recovery: null,
		runtimeRepair: null,
	};

function boundedText(value: unknown, limit = TEXT_LIMIT): value is string {
	return typeof value === "string" && value.length <= limit;
}

function identifier(value: unknown): value is string {
	return boundedText(value, ID_LIMIT) && value.length > 0;
}

function modelGroups(value: unknown): value is ModelGroups {
	const groups = record(value);
	return (
		groups !== null &&
		groups !== undefined &&
		hasOnlyKeys(groups, ["names", "withRoom"]) &&
		[groups.names, groups.withRoom].every((names) => Array.isArray(names) && names.every(identifier))
	);
}

function failureLimit(value: unknown): value is FailureLimit {
	const limit = record(value);
	return (
		limit !== null &&
		limit !== undefined &&
		hasOnlyKeys(limit, ["model", "groups", "resetsAtMs"]) &&
		(limit.model === undefined || identifier(limit.model)) &&
		(limit.groups === undefined || modelGroups(limit.groups)) &&
		(limit.resetsAtMs === undefined || nonNegativeInteger(limit.resetsAtMs))
	);
}

function nullableText(value: unknown, limit = TEXT_LIMIT): boolean {
	return value === null || boundedText(value, limit);
}

function parseRecovery(
	value: unknown,
): StructuredAgentPaneRecoveryV1 | null | undefined {
	if (value === null) return null;
	const candidate = record(value);
	if (
		!candidate ||
		!hasOnlyKeys(candidate, [
			"switchAccountTarget",
			"switchAccountTargetId",
			"signIn",
			"signInDirectory",
			"answered",
			"limit",
			"continuesAtMs",
			"continuesOn",
			"held",
			"moves",
			"goOnWith",
			"goOnWithModel",
			"moveFailure",
		]) ||
		!nullableText(candidate.switchAccountTarget, ID_LIMIT) ||
		(candidate.switchAccountTargetId !== undefined &&
			!identifier(candidate.switchAccountTargetId)) ||
		!nullableText(candidate.signIn) ||
		!nullableText(candidate.signInDirectory, ID_LIMIT) ||
		typeof candidate.answered !== "boolean" ||
		(candidate.limit !== undefined && !failureLimit(candidate.limit)) ||
		(candidate.continuesOn !== undefined && !provider(candidate.continuesOn)) ||
		(candidate.goOnWithModel !== undefined && !goOnWithModel(candidate.goOnWithModel)) ||
		!(
			candidate.continuesAtMs === null ||
			nonNegativeInteger(candidate.continuesAtMs)
		)
	)
		return undefined;
	const held = parseHeld(candidate.held);
	const moves = parseMoves(candidate.moves);
	const goOnWith = parseGoOnWith(candidate.goOnWith);
	const moveFailure = parseMoveFailure(candidate.moveFailure);
	if (
		held === undefined ||
		!moves ||
		goOnWith === undefined ||
		moveFailure === undefined
	)
		return undefined;
	return {
		switchAccountTarget: candidate.switchAccountTarget as string | null,
		...(typeof candidate.switchAccountTargetId === "string" && {
			switchAccountTargetId: candidate.switchAccountTargetId,
		}),
		signIn: candidate.signIn as string | null,
		signInDirectory: candidate.signInDirectory as string | null,
		answered: candidate.answered,
		...(candidate.limit !== undefined && {
			limit: candidate.limit as FailureLimit,
		}),
		continuesAtMs: candidate.continuesAtMs as number | null,
		...(candidate.continuesOn !== undefined && {
			continuesOn: candidate.continuesOn as Provider,
		}),
		held,
		moves,
		goOnWith,
		...(candidate.goOnWithModel !== undefined && {
			goOnWithModel: candidate.goOnWithModel as StructuredAgentPaneRecoveryV1["goOnWithModel"],
		}),
		moveFailure,
	};
}

function goOnWithModel(value: unknown): boolean {
	const offer = record(value);
	return (
		!!offer &&
		hasOnlyKeys(offer, ["name", "moving", "waits", "failed"]) &&
		identifier(offer.name) &&
		typeof offer.moving === "boolean" &&
		(offer.waits === undefined || boundedText(offer.waits)) &&
		(offer.failed === undefined || boundedText(offer.failed))
	);
}

function provider(value: unknown): value is Provider {
	return PROVIDER_IDS.some((id) => id === value);
}

function parseGoOnWith(
	value: unknown,
): StructuredAgentPaneRecoveryV1["goOnWith"] | undefined {
	if (value === null) return null;
	const move = record(value);
	return move &&
		hasOnlyKeys(move, [
			"provider",
			"account",
			"moving",
			"accountId",
			"accountName",
		]) &&
		provider(move.provider) &&
		(move.account === undefined || identifier(move.account)) &&
		typeof move.moving === "boolean" &&
		(move.accountId === undefined || identifier(move.accountId)) &&
		(move.accountName === undefined || boundedText(move.accountName, ID_LIMIT))
		? {
				provider: move.provider,
				...(move.account !== undefined && { account: move.account as string }),
				moving: move.moving,
				...(typeof move.accountId === "string"
					? { accountId: move.accountId }
					: {}),
				...(typeof move.accountName === "string"
					? { accountName: move.accountName }
					: {}),
			}
		: undefined;
}

function parseMoveFailure(
	value: unknown,
): StructuredAgentPaneRecoveryV1["moveFailure"] | undefined {
	if (value === null) return null;
	const failure = record(value);
	return failure &&
		hasOnlyKeys(failure, ["provider", "reason", "failed"]) &&
		provider(failure.provider) &&
		boundedText(failure.reason) &&
		failure.reason.length > 0 &&
		typeof failure.failed === "boolean"
		? {
				provider: failure.provider,
				reason: failure.reason,
				failed: failure.failed,
			}
		: undefined;
}

function parseMoveSide(
	value: unknown,
): StructuredAgentPaneMoveSideV1 | undefined {
	const side = record(value);
	return side &&
		hasOnlyKeys(side, ["account", "organization"]) &&
		identifier(side.account) &&
		(side.organization === null || identifier(side.organization))
		? {
				account: side.account,
				organization: side.organization as string | null,
			}
		: undefined;
}

function parseMoves(value: unknown): StructuredAgentPaneMoveV1[] | undefined {
	if (!Array.isArray(value) || value.length > MOVES_LIMIT) return;
	const moves: StructuredAgentPaneMoveV1[] = [];
	for (const entry of value) {
		const move = record(entry);
		const from = parseMoveSide(move?.from);
		const to = parseMoveSide(move?.to);
		if (
			!move ||
			!hasOnlyKeys(move, [
				"failureItemId",
				"from",
				"to",
				"sharedOrganization",
			]) ||
			!identifier(move.failureItemId) ||
			!from ||
			!to ||
			!(move.sharedOrganization === null || identifier(move.sharedOrganization))
		)
			return;
		moves.push({
			failureItemId: move.failureItemId,
			from,
			to,
			sharedOrganization: move.sharedOrganization as string | null,
		});
	}
	return moves;
}

function parseHeld(
	value: unknown,
): StructuredAgentPaneRecoveryV1["held"] | undefined {
	if (value === null) return null;
	const held = record(value);
	if (
		!held ||
		!hasOnlyKeys(held, [
			"reason",
			"account",
			"detail",
			"project",
			"projectId",
			"profileId",
		]) ||
		!isRecoveryHold(held.reason) ||
		!identifier(held.account)
	)
		return;
	if (
		held.detail !== undefined &&
		!(
			typeof held.detail === "string" &&
			held.detail.length > 0 &&
			held.detail.length <= TEXT_LIMIT
		)
	)
		return;
	if (
		(held.project !== undefined && !boundedText(held.project, ID_LIMIT)) ||
		(held.projectId !== undefined && !identifier(held.projectId)) ||
		(held.profileId !== undefined && !identifier(held.profileId))
	)
		return;
	return {
		reason: held.reason,
		account: held.account,
		...(typeof held.detail === "string" ? { detail: held.detail } : {}),
		...(typeof held.project === "string" ? { project: held.project } : {}),
		...(typeof held.projectId === "string" ? { projectId: held.projectId } : {}),
		...(typeof held.profileId === "string" ? { profileId: held.profileId } : {}),
	};
}

function oneOf<T extends string>(
	values: readonly T[],
	value: unknown,
): value is T {
	return values.includes(value as T);
}

function parseRuntimeRepair(
	value: unknown,
): AgentRuntimeRepairPresentationV1 | null | undefined {
	if (value === null) return null;
	const candidate = record(value);
	if (
		!candidate ||
		!hasOnlyKeys(candidate, [
			"change",
			"conversationHolderSessionId",
			"conversationHolder",
			"supersededBy",
			"cause",
			"check",
			"account",
			"previousAccount",
			"steps",
			"resuming",
			"resumeFailed",
			"resumeReason",
			"details",
		]) ||
		!(
			candidate.change === null ||
			oneOf(AGENT_RUNTIME_REPAIR_CHANGES, candidate.change)
		) ||
		!(
			candidate.cause === null ||
			oneOf(AGENT_RUNTIME_REPAIR_CAUSES, candidate.cause)
		) ||
		// Only a check the app words, which has no other text to mirror.
		!(candidate.check === null || preparationCheck(candidate.check)) ||
		!nullableText(candidate.account) ||
		!nullableText(candidate.previousAccount) ||
		!Array.isArray(candidate.steps) ||
		(candidate.conversationHolderSessionId !== undefined &&
			(!safeOpaqueId(candidate.conversationHolderSessionId) || candidate.steps.length > 0)) ||
		(candidate.conversationHolder !== undefined &&
			(!candidate.conversationHolderSessionId || !isConversationAgent(candidate.conversationHolder))) ||
		(candidate.supersededBy !== undefined &&
			(candidate.conversationHolderSessionId || !isConversationAgent(candidate.supersededBy) || candidate.steps.length > 0)) ||
		candidate.steps.length > AGENT_RUNTIME_REPAIR_STEPS.length ||
		!candidate.steps.every((step) => oneOf(AGENT_RUNTIME_REPAIR_STEPS, step)) ||
		typeof candidate.resuming !== "boolean" ||
		typeof candidate.resumeFailed !== "boolean" ||
		!nullableText(candidate.resumeReason) ||
		!boundedText(candidate.details)
	)
		return undefined;
	return {
		change: candidate.change,
		...(candidate.conversationHolderSessionId && {
			conversationHolderSessionId: candidate.conversationHolderSessionId,
		}),
		...(candidate.conversationHolder && { conversationHolder: candidate.conversationHolder }),
		...(candidate.supersededBy && { supersededBy: candidate.supersededBy }),
		cause: candidate.cause,
		check: candidate.check as string | null,
		account: candidate.account as string | null,
		previousAccount: candidate.previousAccount as string | null,
		steps: [...candidate.steps],
		resuming: candidate.resuming,
		resumeFailed: candidate.resumeFailed,
		resumeReason: candidate.resumeReason as string | null,
		details: candidate.details,
	};
}

const PRESENTATION_FLAGS = [
	"inputLocked",
	"accountMovesLocked",
	"accountBusy",
	"runtimeSwitchLocked",
	"runtimeSwitchBusy",
	"newConversation",
] as const;

export function parseStructuredAgentPanePresentation(
	value: unknown,
): StructuredAgentPanePresentationV1 | undefined {
	const candidate = record(value);
	if (
		candidate?.schemaVersion !== 1 ||
		PRESENTATION_FLAGS.some((flag) => typeof candidate[flag] !== "boolean") ||
		!nullableText(candidate.accountFailure) ||
		(candidate.waitingAccountId !== undefined &&
			!nullableText(candidate.waitingAccountId)) ||
		(candidate.waitingKeepsCurrent !== undefined &&
			typeof candidate.waitingKeepsCurrent !== "boolean") ||
		(candidate.failedAccountId !== undefined &&
			!nullableText(candidate.failedAccountId)) ||
		(candidate.failedAlternativeAccountId !== undefined &&
			!identifier(candidate.failedAlternativeAccountId)) ||
		!nullableText(candidate.conversationFailure)
	)
		return undefined;
	const recovery = parseRecovery(candidate.recovery);
	const runtimeRepair = parseRuntimeRepair(candidate.runtimeRepair);
	if (recovery === undefined || runtimeRepair === undefined) return undefined;
	return {
		schemaVersion: 1,
		inputLocked: candidate.inputLocked as boolean,
		accountMovesLocked: candidate.accountMovesLocked as boolean,
		accountBusy: candidate.accountBusy as boolean,
		accountFailure: candidate.accountFailure as string | null,
		...(candidate.waitingAccountId !== undefined && {
			waitingAccountId: candidate.waitingAccountId as string | null,
		}),
		...(typeof candidate.waitingKeepsCurrent === "boolean" && {
			waitingKeepsCurrent: candidate.waitingKeepsCurrent,
		}),
		...(candidate.failedAccountId !== undefined && {
			failedAccountId: candidate.failedAccountId as string | null,
		}),
		...(typeof candidate.failedAlternativeAccountId === "string" && {
			failedAlternativeAccountId: candidate.failedAlternativeAccountId,
		}),
		runtimeSwitchLocked: candidate.runtimeSwitchLocked as boolean,
		runtimeSwitchBusy: candidate.runtimeSwitchBusy as boolean,
		newConversation: candidate.newConversation as boolean,
		conversationFailure: candidate.conversationFailure as string | null,
		recovery,
		runtimeRepair,
	};
}

const PLAIN_COMMANDS = new Set([
	"new_conversation",
	"dismiss_conversation_failure",
	"recovery_switch_account",
	"recovery_move_provider",
	"recovery_go_on_with_model",
	"sign_in",
	"signed_in",
	"resume_runtime_repair",
]);

export function parseStructuredAgentPaneCommand(
	value: unknown,
): StructuredAgentPaneCommand | undefined {
	const candidate = record(value);
	if (typeof candidate?.kind !== "string") return undefined;
	const { kind } = candidate;
	if (PLAIN_COMMANDS.has(kind)) {
		return hasOnlyKeys(candidate, ["kind"])
			? ({ kind } as StructuredAgentPaneCommand)
			: undefined;
	}
	if (kind === "open_conversation_holder" || kind === "remove_superseded_agent") {
		return hasOnlyKeys(candidate, ["kind", "holderId"]) && isDureDomainIdV1(candidate.holderId)
			? { kind, holderId: candidate.holderId }
			: undefined;
	}
	if (kind === "switch_account") {
		return hasOnlyKeys(candidate, ["kind", "accountId"]) &&
			(candidate.accountId === null || identifier(candidate.accountId))
			? { kind, accountId: candidate.accountId as string | null }
			: undefined;
	}
	if (kind === "switch_to_terminal") {
		if (
			!hasOnlyKeys(candidate, [
				"kind",
				"sourceStopPolicy",
				"expectedSourceRevision",
			]) ||
			(candidate.sourceStopPolicy !== "preserve" &&
				candidate.sourceStopPolicy !== "discard") ||
			(candidate.expectedSourceRevision !== undefined &&
				!nonNegativeInteger(candidate.expectedSourceRevision))
		)
			return undefined;
		return {
			kind,
			sourceStopPolicy: candidate.sourceStopPolicy,
			...(candidate.expectedSourceRevision !== undefined
				? { expectedSourceRevision: candidate.expectedSourceRevision as number }
				: {}),
		};
	}
	return undefined;
}

export function parseStructuredAgentPaneCommandOutcome(
	value: unknown,
): StructuredAgentPaneCommandOutcome | undefined {
	const candidate = record(value);
	if (
		candidate?.kind !== "runtime_transition_refused" ||
		!hasOnlyKeys(candidate, ["kind", "refusal"])
	)
		return undefined;
	const refusal = parseAgentRuntimeTransitionRefusal(candidate.refusal);
	return refusal ? { kind: "runtime_transition_refused", refusal } : undefined;
}
