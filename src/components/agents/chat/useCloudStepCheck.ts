import { useEffect, useMemo, useRef } from "react";
import { useWorkAgentLogin } from "@/components/work/useWorkNeedsSignIn";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	beginCloudStepWait,
	CLOUD_STEP_WAIT_MS,
	endCloudStepWait,
	environmentStep,
	goesOn,
	openCloudStepWait,
	type PublishedEnvironment,
	updateCloudStepWait,
	useCloudStepWait,
} from "@/lib/agents/chat/cloudStepWait";
import { latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { useCloudStep, useCloudStepOwner } from "@/lib/agents/chat/cloudStep";
import { presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { useLoginSignedInAt } from "@/lib/agents/loginIdentity";
import { readCloudStep } from "@/lib/work/cloudPlace";
import { openNewCloudAgent } from "@/lib/work/openNewCloudAgent";
import { isFullWindow, isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";

const EVERY_MS = 15_000;

/** What a missing cloud step's question shows once its button was pressed. */
export interface CloudStepCheck {
	/** Called as the person presses the step's own button. */
	begin(): void;
	end(): void;
	readonly waiting: boolean;
	/** Whether the message can be sent again now: a send that failed offers it. */
	readonly canSend: boolean;
	readonly other?: PublishedEnvironment;
	/** Opens New with that environment picked. */
	readonly newAgent?: () => void;
}

/** After the person pressed the button of the step that the newest failed turn
 * waits for, looks whether it is done and sends the turn's message again, once.
 * `resend` is there while Try again is. Undefined where Dure can't tell. */
export function useCloudStepCheck(
	session: AgentChatSessionView,
	resend: (() => void) | undefined,
): CloudStepCheck | undefined {
	const { agentId, backendProfileId } = session.draftIdentity;
	const latestFailure = session.page?.latestFailure;
	const rows = session.page?.rows;
	const failure = useMemo(() => latestTurnFailure(latestFailure, rows), [latestFailure, rows]);
	// A later failure isn't about the start.
	const started = session.page?.binding.providerConversationRef != null;
	const itemId = failure?.itemId;
	const asks = failure && presentTurnFailure(failure.reason, failure.cause).asks;
	const forEnvironment = asks === "agents.chat.cloudStep.environment";
	const agent = useStore((state) => state.agents.find(({ id }) => id === agentId));
	const signedInAtMs = useLoginSignedInAt(useWorkAgentLogin(agent));
	const profile = session.page?.binding.executionProfile;
	const referenceId = profile?.kind === "credential_reference" ? profile.reference_id : undefined;
	const generation =
		profile?.kind === "credential_reference" ? profile.credential_generation : undefined;
	const provider = agent?.provider;
	// A sign-in opens in a workspace window, which alone learns that it worked.
	const knows =
		provider !== undefined && (forEnvironment ? Boolean(referenceId && generation) : isFullWindow());
	const wait = useCloudStepWait(itemId);
	const open = !started && asks !== undefined && knows && backendProfileId === "local";
	// Not now, said of this account and project anywhere, ends it too.
	const asked = useCloudStep(useCloudStepOwner(session.draftIdentity), asks) !== undefined;
	const waiting = open && asked && wait !== undefined && goesOn(wait);
	const sinceMs = wait?.sinceMs;
	const resendRef = useRef(resend);
	resendRef.current = resend;
	const canSend = resend !== undefined;

	useEffect(() => {
		if (!waiting || !itemId || sinceMs === undefined) return;
		const left = sinceMs + CLOUD_STEP_WAIT_MS - Date.now();
		if (left <= 0) return endCloudStepWait(itemId);
		const timer = setTimeout(() => endCloudStepWait(itemId), left);
		return () => clearTimeout(timer);
	}, [waiting, itemId, sinceMs]);

	useEffect(() => {
		if (!waiting || !canSend || !itemId || sinceMs === undefined) return;
		const send = () => {
			if (!resendRef.current || !openCloudStepWait(itemId)) return;
			updateCloudStepWait(itemId, { sent: true });
			resendRef.current();
		};
		if (!forEnvironment) {
			if (signedInAtMs !== undefined && signedInAtMs > sinceMs) send();
			return;
		}
		if (!provider || !referenceId || !generation) return;
		let current = true;
		let reading = false;
		const look = async () => {
			if (reading) return;
			reading = true;
			try {
				const { catalog, environmentId } = await readCloudStep(
					provider,
					{ referenceId, credentialGeneration: generation },
					agentId,
				);
				if (!current || !catalog) return;
				const goingOn = openCloudStepWait(itemId);
				if (!goingOn) return;
				const { before } = goingOn;
				if (!before) return updateCloudStepWait(itemId, { before: catalog.map(({ id }) => id) });
				const step = environmentStep(environmentId, before, catalog);
				if (step === "ready") send();
				else if (step !== "waiting") updateCloudStepWait(itemId, { other: step });
			} catch {
				// The next look may answer. Try again stays beside this.
			} finally {
				reading = false;
			}
		};
		const lookNow = () => void look();
		lookNow();
		const timer = setInterval(lookNow, EVERY_MS);
		window.addEventListener("focus", lookNow);
		return () => {
			current = false;
			clearInterval(timer);
			window.removeEventListener("focus", lookNow);
		};
	}, [waiting, canSend, itemId, sinceMs, forEnvironment, signedInAtMs, provider, referenceId, generation, agentId]);

	if (!open || !itemId) return undefined;
	const other = wait?.ended ? undefined : wait?.other;
	const projectId = agent?.projectId;
	return {
		begin: () => beginCloudStepWait(itemId),
		end: () => endCloudStepWait(itemId),
		// Without what was published before, Dure couldn't tell what is new.
		waiting: waiting && (!forEnvironment || wait?.before !== undefined),
		canSend,
		other,
		newAgent:
			other && provider && referenceId && projectId && isMainWindow()
				? () => openNewCloudAgent({ provider, accountId: referenceId, projectId, environmentId: other.id })
				: undefined,
	};
}
