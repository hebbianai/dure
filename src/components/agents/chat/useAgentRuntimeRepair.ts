import { useCallback, useEffect, useState } from "react";
import { create } from "zustand";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import {
	type AgentRuntimeRepairPresentationV1,
	type AgentRuntimeRepairResumeFailure,
	agentRuntimeRepairSteps,
	conversationAgent,
	presentAgentRuntimeRepair,
	resumeFailureCheck,
} from "@/lib/agents/agentRuntimeRepair";
import { credentialAccountName } from "@/lib/agents/agentLaunchCredential";
import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";

/** The Agent's runtime change parked for repair, as its owner presents and
 * acts on it. */
export interface AgentRuntimeRepairOwner {
	readonly presentation: AgentRuntimeRepairPresentationV1;
	/** Restarts the Agent as it was before the change. */
	resume(): void;
	/** A new sign-in to the account it runs on started, so a Resume may work
	 * again where the sign-in had failed. */
	noteSignIn(): void;
}

/** What happened to the last Resume of one parked change. */
interface ResumeAttempt {
	readonly operationId: string;
	readonly failure?: AgentRuntimeRepairResumeFailure;
}

/** The parked change each Agent's account was last signed in for, whichever
 * surface did it: the one that offers Resume then may be another one. */
const useSignedInFor = create<Readonly<Record<string, string | undefined>>>()(() => ({}));

/** A refused Resume's code and words, with the check of the account's
 * folder its login failed when the refusal names one (#2662). */
function resumeFailureOf(
	error: DureBackendRequestError,
): AgentRuntimeRepairResumeFailure {
	const check = resumeFailureCheck(error.code, error.details);
	return { code: error.code, message: error.message, ...(check && { check }) };
}

/** Reads afresh whether a change is parked for the Agent: past the snapshot
 * a pane holds, as when a send was refused for want of a runtime. Loaded on
 * use, so a surface does not carry the runtime transition machinery. */
export function refreshAgentRuntimeRepairOf(agentId: string): void {
	void loadRuntimeActions()
		.then(({ refreshAgentRuntimeRepair }) => refreshAgentRuntimeRepair(agentId))
		.catch(() => {});
}

let runtimeActions:
	| Promise<typeof import("@/lib/agents/agentRuntimeTransitionAction")>
	| undefined;
/** One load of the runtime actions for every surface's reads and Resumes. */
const loadRuntimeActions = () => {
	runtimeActions ??= import("@/lib/agents/agentRuntimeTransitionAction").catch(
		(error: unknown) => {
			// A load that failed is tried again next time.
			runtimeActions = undefined;
			throw error;
		},
	);
	return runtimeActions;
};

/** The Agent's runtime change parked for repair, if one is, with the ways on
 * this surface offers. The Chat pane owns it and mirrors it to the Agent's
 * large window. Its last Resume and sign-in belong to the change they were
 * made for: a change parked after them starts without either. */
export function useAgentRuntimeRepair(
	agentId: string,
	surface: { backendProfileId: string; canSignIn: boolean; canChooseAccount: boolean },
): AgentRuntimeRepairOwner | undefined {
	const repair = useStore((state) => {
		const notice = state.agentRuntimeRepair[agentId];
		return notice?.routeAuthority.profileId === surface.backendProfileId
			? notice
			: undefined;
	});
	const accounts = useStore((state) => state.accounts);
	const holder = conversationAgent(repair);
	const holderName = useAgentTitle(useStore(({ agents, projects }) => {
		if (!holder) return undefined;
		const target = resolveBackendAgentTarget(agents, projects, holder.agentId, surface.backendProfileId);
		return target.kind === "match" ? target.agent : undefined;
	}));
	const [resuming, setResuming] = useState<string>();
	const [attempt, setAttempt] = useState<ResumeAttempt>();
	const signedInFor = useSignedInFor((state) => state[agentId]);
	// Every surface that shows the change reads it when it opens, so one with
	// no pane of the Agent beside it shows it too.
	useEffect(() => refreshAgentRuntimeRepairOf(agentId), [agentId]);
	const resume = useCallback(async () => {
		if (!repair || !("failureKind" in repair)) return;
		const { operationId } = repair;
		setResuming(operationId);
		setAttempt(undefined);
		try {
			const { resumeAgentRuntimeRepair } = await loadRuntimeActions();
			await resumeAgentRuntimeRepair(agentId, repair);
			setAttempt({ operationId });
		} catch (error) {
			// A sign-in noted before this Resume did not make it start.
			useSignedInFor.setState({ [agentId]: undefined });
			setAttempt({
				operationId,
				failure:
					error instanceof DureBackendRequestError
						? resumeFailureOf(error)
						: { code: agentChatErrorMessage(error), message: "" },
			});
		} finally {
			setResuming(undefined);
		}
	}, [agentId, repair]);
	const noteSignIn = useCallback(() => {
		if (repair) useSignedInFor.setState({ [agentId]: repair.operationId });
	}, [agentId, repair]);
	if (!repair) return undefined;
	const current = (id: string | undefined) => id === repair.operationId;
	const failure = current(attempt?.operationId) ? attempt?.failure : undefined;
	return {
		presentation: presentAgentRuntimeRepair(repair, {
			steps: agentRuntimeRepairSteps(repair, {
				signedIn: current(signedInFor),
				...surface,
				...(failure ? { resumeFailure: failure } : {}),
			}),
			resuming: current(resuming),
			...(failure ? { resumeFailure: failure } : {}),
			accountName: (account) => credentialAccountName(account, accounts),
			holderName,
		}),
		resume: () => void resume(),
		noteSignIn,
	};
}
