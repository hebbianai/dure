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
import { ownLoginFailure } from "../../../cli/lib/contracts/agent-login-failures.mjs";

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
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	/** Which change it was, from the backend's intent for it; `unknown` when
	 * that could not be read, as from an older backend. */
	readonly change?: AgentRuntimeRepairChange | "unknown";
}

/** What a Chat surface shows of a parked change, as plain JSON a large
 * window can mirror: the change and why it did not start, the ways on, the
 * last Resume, and the technical details a person may copy. */
export interface AgentRuntimeRepairPresentationV1 {
	readonly change: AgentRuntimeRepairChange | null;
	readonly cause: AgentRuntimeRepairCause | null;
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
	return {
		operationId: observation.operationId,
		failureKind: observation.failureKind,
		providerCode: observation.providerCode,
		routeAuthority: observation.routeAuthority,
	};
}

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
 * it keeps Resume after another account. A Resume that itself failed on that sign-in
 * lasts the same way. Any other failure may clear, and Resume restarts it
 * as it was. */
export function agentRuntimeRepairSteps(
	repair: Pick<AgentRuntimeRepair, "failureKind" | "change">,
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
	if (signedIn) return ["resume", ...another];
	return canSignIn ? ["sign_in", ...another] : [...another, "resume"];
}

const DETAILS_LIMIT = 4_096;
const REASON_LIMIT = 1_024;

/** The parked change as a Chat surface shows it. `resumeFailure` is the
 * code and message of this change's last Resume, if it failed. */
export function presentAgentRuntimeRepair(
	repair: AgentRuntimeRepair,
	{
		steps,
		resuming,
		resumeFailure,
	}: {
		steps: readonly AgentRuntimeRepairStep[];
		resuming: boolean;
		resumeFailure?: AgentRuntimeRepairResumeFailure;
	},
): AgentRuntimeRepairPresentationV1 {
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
		steps,
		resuming,
		resumeFailed: resumeFailure !== undefined,
		resumeReason: reason,
		// Bounded like the pane's other texts, so its large window can trust it.
		details: [
			`change: ${change}`,
			`failure: ${repair.failureKind} (${repair.providerCode})`,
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
	left: AgentRuntimeRepair | undefined,
	right: AgentRuntimeRepair | undefined,
): boolean {
	if (!left || !right) return left === right;
	return (
		left.operationId === right.operationId &&
		left.failureKind === right.failureKind &&
		left.providerCode === right.providerCode &&
		left.change === right.change &&
		sameDureBackendRouteAuthority(left.routeAuthority, right.routeAuthority)
	);
}
