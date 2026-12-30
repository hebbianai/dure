import { create } from "zustand";
import { isMoveAsking, isMoveAtLimit, isSwitchNotFailed } from "@/lib/agents/accountSwitchFailure";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { backendKeepsProviderMove } from "@/lib/agents/agentRuntimeAtRest";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { providerMoveFailureReason } from "@/lib/agents/providerMove";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import {
	keptForProjects,
	isProjectAccountsNotAllowed,
	type ProjectAccountsManualMoveOverrideV1,
	projectAccountsGoesByOtherApp,
	runWithManualMoveOverride,
} from "@/lib/ipc/dureProjectAccounts";
import { dismissToast, showErrorToast, showToast } from "@/lib/toast";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import { type Agent, PROVIDERS, type Provider } from "@/types";

/** A move to another provider chosen in a menu (#2857). */
interface ProviderMoveRequest {
	readonly agentId: string;
	readonly backendProfileId: string | undefined;
	readonly provider: Provider;
	readonly credentialId: string;
	/** The login's name, for what the window asks about it. */
	readonly accountName: string;
}

/** What the person agreed to so far. */
interface MoveAgreement {
	readonly keptFor?: string;
	/** Stops the work the agent did at this state, and no other. */
	readonly stopAtRevision?: number;
	/** Goes to a login outside the project's accounts (#4643), and on a server
	 * that takes changes from another computer's Dure, from this one instead. */
	readonly outsideProject?: "allowed" | "replacesOtherApp";
	/** Its backend keeps the move until the agent's turn ends. */
	readonly whenIdle?: true;
}

/** A move that waits for its person's answer, and what a yes agrees to. The
 * question is the window's: the menu that chose the move has closed. */
export const useAgentProviderMoveQuestion = create<{
	question: {
		readonly move: ProviderMoveRequest;
		readonly asks: "stop" | "outsideProject" | "otherApp";
		readonly agrees: MoveAgreement;
		/** The agent's backend can keep the move until the turn ends. */
		readonly mayWait?: boolean;
	} | null;
}>(() => ({ question: null }));

export const closeAgentProviderMoveQuestion = () => useAgentProviderMoveQuestion.setState({ question: null });

/** The agent, its project and the backend a signed move goes to. */
export function providerMovePlace(agentId: string) {
	const { agents, projects } = useStore.getState();
	const agent: Agent | undefined = agents.find(({ id }) => id === agentId);
	const project = projects.find(({ id }) => id === agent?.projectId);
	return {
		agent,
		project,
		profileId: (agent && agentRuntimeTransitionBackendProfileId(agent, project)) ?? "local",
	};
}

/** Moves an agent to another provider's login. What stops work or leaves the
 * project's accounts is asked first, by the window, and done only as `agreed`. */
export async function moveAgentToProvider(move: ProviderMoveRequest, agreed: MoveAgreement = {}): Promise<void> {
	const { agentId, backendProfileId, provider, credentialId } = move;
	const { stopAtRevision, outsideProject, whenIdle } = agreed;
	const target = PROVIDERS[provider].label;
	const moving = showToast(t("agents.chat.recovery.goOnWithMoving", { provider: target }), { ms: 60_000 });
	const perform = (projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1) =>
		agentCredentialPort(agentId, backendProfileId).switch(credentialId, {
			targetProviderId: provider,
			...(stopAtRevision !== undefined && { stopAtRevision }),
			...(whenIdle && { whenIdle }),
			...(projectAccountsOverride && { projectAccountsOverride }),
		});
	try {
		if (whenIdle) {
			const { kind } = await perform();
			if (kind === "scheduled") showToast(t("agents.move.waits", { provider: target }));
			return;
		}
		await usageLimitHandoffState.settleBy(
			usageLimitHandoffState.beginAgain(agentId, { provider, credentialId }),
			() =>
				outsideProject
					? runWithManualMoveOverride(
							providerMovePlace(agentId).profileId,
							agentId,
							{ kind: "account", providerId: provider, accountId: credentialId },
							perform,
							{ replace: outsideProject === "replacesOtherApp" },
						)
					: perform(),
			stopAtRevision !== undefined,
		);
	} catch (error) {
		// Leave to wait was for this try alone.
		const { whenIdle: _, ...agreedFor } = agreed;
		const ask = (asks: "stop" | "outsideProject" | "otherApp", agrees: MoveAgreement) =>
			useAgentProviderMoveQuestion.setState({ question: { move, asks, agrees: { ...agreedFor, ...agrees } } });
		if (error instanceof DureAgentRuntimeSourceActiveError && error.waitable && error.expectedSourceRevision !== undefined) {
			// A yes to leave the project's accounts holds for a move made now.
			const mayWait = !whenIdle && !outsideProject && (await backendKeepsProviderMove(providerMovePlace(agentId).profileId));
			return useAgentProviderMoveQuestion.setState({
				question: { move, asks: "stop", agrees: { ...agreedFor, stopAtRevision: error.expectedSourceRevision }, mayWait },
			});
		}
		let reason = providerMoveFailureReason(error instanceof Error ? error.message : String(error));
		if (!outsideProject && isProjectAccountsNotAllowed(error)) {
			if (isMainWindow())
				return ask("outsideProject", {
					outsideProject: "allowed",
					keptFor: keptForProjects(error),
				});
			reason = t("agents.projectAccounts.mainWindowOnly");
		} else if (outsideProject === "allowed" && projectAccountsGoesByOtherApp(error))
			return ask("otherApp", { outsideProject: "replacesOtherApp" });
		// One that waits for the folder's answer, goes on or may have gone
		// through didn't fail: its own sentence says so (#2662).
		if (isMoveAsking(error) || isMoveAtLimit(error) || isSwitchNotFailed(error)) showToast(reason, { ms: 10_000 });
		else showErrorToast(t("agents.chat.recovery.goOnWithFailed", { provider: target, reason }));
	} finally {
		dismissToast(moving);
	}
}
