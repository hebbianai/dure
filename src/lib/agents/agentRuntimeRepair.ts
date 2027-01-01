import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import type {
	DureAgentRuntimeInspectResultV1,
	DureAgentRuntimeTransitionIntentV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { DureAgentRuntimeTargetFailureKindV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import {
	type DureBackendRouteAuthorityV1,
	sameDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendRoute";
import {
	ownLoginFailure,
	preparationCheck,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";
import { type ConversationAgent, isConversationAgent } from "../../../cli/lib/contracts/conversation-writer-reasons.mjs";

/** Which runtime change did not start the Agent, from the backend's intent
 * for it. `restart` restarted it as it was, as a Resume does. */
export type AgentRuntimeRepairChange =
	| "account"
	| "view"
	| "settings"
	| "folder"
	| "restart";

/** A way on from a parked change: Resume, a new sign-in to the account it
 * runs on, or another account. */
export type AgentRuntimeRepairStep = "resume" | "sign_in" | "choose_account";

/** A runtime change, such as an account switch, whose provider did not
 * start. The backend stopped the Agent's runtime for that change and parked
 * it for repair: nothing runs, and input queued for the Agent waits. Resume
 * restarts the Agent as it was before the change, as `dure runs resume`
 * does. */
export interface AgentRuntimeRepair {
	/** The parked change; Resume repairs only this one. */
	readonly operationId: string;
	readonly failureKind: DureAgentRuntimeTargetFailureKindV1;
	/** Why its provider did not start, in the provider's diagnostic code. */
	readonly providerCode: string;
	/** The check of the account's folder its login failed, when the backend
	 * names one this app words (`agentRuntimeFailureCheck`). */
	readonly check?: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	/** Which change it was, from the backend's intent for it; `unknown` when
	 * that could not be read, as from an older backend. */
	readonly change?: AgentRuntimeRepairChange | "unknown";
	/** The account whose login the change starts on: its credential
	 * reference, `null` for the provider's own login. */
	readonly account?: string | null;
	/** The account the Agent ran on before the change, which Resume restarts
	 * it on, from the backend's intent. */
	readonly from?: string | null;
}

/** A held wake keeps retrying. A conversation deliberately continued in
 * another Agent ended this wake. Neither can authorize Resume. */
type ConversationNotice = {
	readonly operationId: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly change?: never;
	readonly from?: never;
} & (
	| { readonly conversationHolderSessionId: string; readonly conversationHolder?: ConversationAgent }
	| { readonly supersededBy: ConversationAgent }
);

export type AgentRuntimeNotice = AgentRuntimeRepair | ConversationNotice;

/** Where this conversation can be opened, if the backend named an Agent. */
export function conversationAgent(notice: AgentRuntimeNotice | undefined) {
	if (!notice || "failureKind" in notice) return undefined;
	return "supersededBy" in notice ? notice.supersededBy : notice.conversationHolder;
}

/** What a Chat surface shows of a parked change, as plain JSON a large
 * window can mirror: the change and why it did not start, the ways on, the
 * last Resume, and the technical details a person may copy. */
export interface AgentRuntimeRepairPresentationV1 {
	readonly conversationHolderSessionId?: string;
	readonly conversationHolder?: ConversationAgent;
	readonly supersededBy?: ConversationAgent;
	readonly change: AgentRuntimeRepairChange | null;
	readonly cause: AgentRuntimeRepairCause | null;
	/** The check of the account's folder behind a `sign_in` cause, when the
	 * app words it: the change's, or the last Resume's once one failed. */
	readonly check: string | null;
	/** The name of the account whose login failed that check, when known. */
	readonly account: string | null;
	/** The name of the account Resume restarts it on, when known. */
	readonly previousAccount: string | null;
	readonly steps: readonly AgentRuntimeRepairStep[];
	readonly resuming: boolean;
	/** The last Resume of this change did not restart the Agent. */
	readonly resumeFailed: boolean;
	/** Why, in the words the backend gave, when it gave any. */
	readonly resumeReason: string | null;
	readonly details: string;
}

/** How the last Resume of a change failed, as its error said. */
export interface AgentRuntimeRepairResumeFailure {
	readonly code: string;
	readonly message: string;
	/** The check of the account's folder the login it restarts on failed,
	 * when the refusal names one this app words (`resumeFailureCheck`). */
	readonly check?: string;
}

/** Why the provider did not start, in the words a person can act on: the
 * account's sign-in, or the provider itself. */
export type AgentRuntimeRepairCause = "sign_in" | "start";

const CAUSES: Partial<
	Record<DureAgentRuntimeTargetFailureKindV1, AgentRuntimeRepairCause>
> = {
	credential_unavailable: "sign_in",
	credential_stale: "sign_in",
	runtime_unavailable: "start",
	launch_failed: "start",
};

export const AGENT_RUNTIME_REPAIR_CHANGES: readonly AgentRuntimeRepairChange[] =
	["account", "view", "settings", "folder", "restart"];
export const AGENT_RUNTIME_REPAIR_STEPS: readonly AgentRuntimeRepairStep[] = [
	"resume",
	"sign_in",
	"choose_account",
];
export const AGENT_RUNTIME_REPAIR_CAUSES: readonly AgentRuntimeRepairCause[] = [
	"sign_in",
	"start",
];

/** The change a runtime inspection shows parked for repair, if any. */
export function agentRuntimeRepair(
	observation: DureAgentRuntimeInspectResultV1,
): AgentRuntimeRepair | undefined {
	if (observation.state !== "repair_required") return undefined;
	const check = agentRuntimeFailureCheck(observation);
	return {
		operationId: observation.operationId,
		failureKind: observation.failureKind,
		providerCode: observation.providerCode,
		...(check && { check }),
		account: accountOf(observation.targetExecutionProfile),
		routeAuthority: observation.routeAuthority,
	};
}

/** The account a runtime profile runs on: its credential reference, `null`
 * for the provider's own login. */
export const accountOf = (profile: AgentExecutionProfileV1): string | null =>
	profile.kind === "credential_reference" ? profile.reference_id : null;

/** What the backend's intent for a parked change says of it: which change
 * it was, and the account Resume restarts it on. */
export function agentRuntimeRepairIntent(
	intent: DureAgentRuntimeTransitionIntentV1,
): Pick<AgentRuntimeRepair, "change" | "from"> {
	return {
		change: agentRuntimeRepairChange(intent),
		from: accountOf(intent.sourceExecutionProfile),
	};
}

/** The check of the account's folder a parked change's login failed, when
 * this app words it: only a login the account registry refused as one that
 * can't be used names one, and only from the closed list the CLI words
 * (#2662). A stale login is fixed by choosing the account again instead. */
export function agentRuntimeFailureCheck({
	failureKind,
	failureCheck,
}: {
	failureKind: DureAgentRuntimeTargetFailureKindV1;
	failureCheck?: string;
}): string | undefined {
	return failureKind === "credential_unavailable"
		? preparationCheck(failureCheck)
		: undefined;
}

/** The check of the account's folder a refused Resume names as
 * `details.reasonCheck`, when it refused the login it restarts on as one
 * that can't be used and this app words the check (#2662). */
export function resumeFailureCheck(
	code: string,
	details: Readonly<Record<string, unknown>> | undefined,
): string | undefined {
	return ownLoginFailure(code) === "managed_provider_credential_unavailable"
		? preparationCheck(details?.reasonCheck)
		: undefined;
}

/** What fixes a failed check of the account's folder, where it isn't the
 * folder itself, after which Resume starts it: a new sign-in to the
 * account, or the account added again under another name, since a sign-in
 * file that can't be trusted stays with its name. */
/** Whether a restart can only stop on `check` again, a sign-in file that
 * can't be trusted: only another account helps. */
export const needsAnotherAccount = (check: string | undefined): boolean =>
	check !== undefined && CHECK_FIX[check] === "new_account";

const CHECK_FIX: Readonly<Partial<Record<string, "sign_in" | "new_account">>> =
	{
		provider_account_login_exposed: "sign_in",
		provider_account_login_untrusted: "new_account",
		credential_file_untrusted: "new_account",
	};

function sameAccount(
	left: AgentExecutionProfileV1,
	right: AgentExecutionProfileV1,
): boolean {
	return left.kind === "credential_reference"
		? right.kind === "credential_reference" &&
				left.reference_id === right.reference_id
		: right.kind === left.kind;
}

/** Which change the backend's intent describes, by what it changes first:
 * the folder, the View, the account, then the launch settings. */
export function agentRuntimeRepairChange(
	intent: DureAgentRuntimeTransitionIntentV1,
): AgentRuntimeRepairChange {
	if (intent.workspaceMovePlan) return "folder";
	if (intent.sourceInteractionProfile !== intent.targetInteractionProfile)
		return "view";
	if (
		!sameAccount(intent.sourceExecutionProfile, intent.targetExecutionProfile)
	)
		return "account";
	const source = intent.sourceLaunchSelection;
	const target = intent.targetLaunchSelection;
	return source.model !== target.model ||
		source.effort !== target.effort ||
		source.permissionMode !== target.permissionMode
		? "settings"
		: "restart";
}

/** Whether a Resume failed because the sign-in of the account it restarts on
 * cannot be prepared, before the backend takes it: its reference is gone, or
 * the account registry refused that login (`OWN_LOGIN_REFUSALS`, #2662). */
const signInFailed = (code: string): boolean =>
	code === "credential_reference_unavailable" ||
	ownLoginFailure(code) !== undefined;

/** Why a change or its last Resume did not start the Agent: the Resume's
 * reason once one failed, since that is what the next step must answer. */
function repairCause(
	repair: Pick<AgentRuntimeRepair, "failureKind">,
	resumeFailure: AgentRuntimeRepairResumeFailure | undefined,
): AgentRuntimeRepairCause | null {
	if (resumeFailure) return signInFailed(resumeFailure.code) ? "sign_in" : null;
	return agentRuntimeFailureCause(repair.failureKind);
}

/** Why a target did not start, from the backend's failure kind alone. */
export function agentRuntimeFailureCause(
	failureKind: DureAgentRuntimeTargetFailureKindV1,
): AgentRuntimeRepairCause | null {
	return CAUSES[failureKind] ?? null;
}

/** The ways on from a parked change. A change that failed on the sign-in of
 * the account it already ran on fails the same way again on Resume, which
 * restarts it on that account; until a new sign-in, its ways on are signing
 * in again and another account. A surface that cannot sign in, as for a
 * login whose folder it can't tell, cannot see one made elsewhere either, so
 * it keeps Resume after another account. A login that failed a check of
 * its account's folder is fixed as `CHECK_FIX` says: in that folder, so
 * Resume comes first, or by another account, with no Resume. A Resume
 * that itself failed on that sign-in
 * lasts the same way. Any other failure may clear, and Resume restarts it
 * as it was. */
export function agentRuntimeRepairSteps(
	repair: Pick<AgentRuntimeRepair, "failureKind" | "change" | "check">
		| ConversationNotice,
	{
		signedIn,
		canSignIn,
		canChooseAccount,
		resumeFailure,
	}: {
		signedIn: boolean;
		canSignIn: boolean;
		canChooseAccount: boolean;
		resumeFailure?: AgentRuntimeRepairResumeFailure;
	},
): AgentRuntimeRepairStep[] {
	if (!("failureKind" in repair)) return [];
	const signInLasts = resumeFailure
		? repairCause(repair, resumeFailure) === "sign_in"
		: agentRuntimeFailureCause(repair.failureKind) === "sign_in" &&
			repair.change !== undefined &&
			repair.change !== "unknown" &&
			repair.change !== "account";
	if (!signInLasts) return ["resume"];
	const another: AgentRuntimeRepairStep[] = canChooseAccount
		? ["choose_account"]
		: [];
	// The check the last Resume failed, once one did; else the change's.
	const check = resumeFailure ? resumeFailure.check : repair.check;
	const fix = check === undefined ? undefined : (CHECK_FIX[check] ?? "folder");
	if (needsAnotherAccount(check)) return another;
	if (signedIn || fix === "folder") return ["resume", ...another];
	return canSignIn ? ["sign_in", ...another] : [...another, "resume"];
}

const DETAILS_LIMIT = 4_096;
const REASON_LIMIT = 1_024;

/** The parked change as a Chat surface shows it. `resumeFailure` is the
 * code and message of this change's last Resume, if it failed. */
export function presentAgentRuntimeRepair(
	repair: AgentRuntimeNotice,
	{
		steps,
		resuming,
		resumeFailure,
		accountName,
		holderName,
	}: {
		steps: readonly AgentRuntimeRepairStep[];
		resuming: boolean;
		resumeFailure?: AgentRuntimeRepairResumeFailure;
		/** Names an account by its credential reference, `null` for the
		 * provider's own login; without it, no account is named. */
		accountName?: (account: string | null) => string;
		holderName?: string;
	},
): AgentRuntimeRepairPresentationV1 {
	if (!("failureKind" in repair)) {
		const named = ({ agentId, name }: ConversationAgent) => {
			const visible = { agentId, name: holderName };
			return isConversationAgent(visible) ? visible : { agentId, name };
		};
		const session = "conversationHolderSessionId" in repair
			? repair.conversationHolderSessionId
			: undefined;
		return {
			...("supersededBy" in repair
				? { supersededBy: named(repair.supersededBy) }
				: {
						conversationHolderSessionId: session,
						...(repair.conversationHolder && { conversationHolder: named(repair.conversationHolder) }),
					}),
			change: null,
			cause: null,
			check: null,
			account: null,
			previousAccount: null,
			steps: [],
			resuming: false,
			resumeFailed: false,
			resumeReason: null,
			details: `${session ? `session: ${session}\n` : ""}operation: ${repair.operationId}`,
		};
	}
	const named = (account: string | null | undefined) =>
		accountName && account !== undefined ? accountName(account) : null;
	// Resume restarts it on the account it ran on before, which the intent
	// names: unknown while that wasn't read.
	const resumesOn = repair.from;
	const change = repair.change ?? "unknown";
	// A sentence, not a bare code: the code stays in the details.
	const reason =
		resumeFailure &&
		resumeFailure.message !== resumeFailure.code &&
		/\s/.test(resumeFailure.message.trim())
			? resumeFailure.message.trim().slice(0, REASON_LIMIT)
			: null;
	return {
		change: change === "unknown" ? null : change,
		cause: repairCause(repair, resumeFailure),
		check: (resumeFailure ? resumeFailure.check : repair.check) ?? null,
		// Once a Resume failed, the login that failed is the one it restarts on.
		account: named(resumeFailure ? resumesOn : repair.account),
		previousAccount: named(resumesOn),
		steps,
		resuming,
		resumeFailed: resumeFailure !== undefined,
		resumeReason: reason,
		// Bounded like the pane's other texts, so its large window can trust it.
		details: [
			`change: ${change}`,
			`failure: ${repair.failureKind} (${repair.providerCode})${
				repair.check ? ` · ${repair.check}` : ""
			}`,
			`operation: ${repair.operationId}`,
			...(resumeFailure
				? [
						`resume: ${resumeFailure.code}${
							resumeFailure.message &&
							resumeFailure.message !== resumeFailure.code
								? ` · ${resumeFailure.message}`
								: ""
						}`,
					]
				: []),
		]
			.join("\n")
			.slice(0, DETAILS_LIMIT),
	};
}

export function sameAgentRuntimeRepair(
	left: AgentRuntimeNotice | undefined,
	right: AgentRuntimeNotice | undefined,
): boolean {
	if (!left || !right) return left === right;
	if (
		left.operationId !== right.operationId ||
		!sameDureBackendRouteAuthority(left.routeAuthority, right.routeAuthority)
	)
		return false;
	if (!("failureKind" in left)) {
		if ("failureKind" in right) return false;
		const a = conversationAgent(left);
		const b = conversationAgent(right);
		if (a?.agentId !== b?.agentId || a?.name !== b?.name) return false;
		if ("supersededBy" in left) return "supersededBy" in right;
		return "conversationHolderSessionId" in right &&
			left.conversationHolderSessionId === right.conversationHolderSessionId;
	}
	if (!("failureKind" in right)) return false;
	return (
		left.failureKind === right.failureKind &&
		left.providerCode === right.providerCode &&
		left.check === right.check &&
		left.change === right.change &&
		left.account === right.account &&
		left.from === right.from
	);
}
