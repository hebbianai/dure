// A task whose place Dure chose goes on here when the cloud surely never took
// it (#4429), as `dure run --cloud-if-possible` does (run-cloud-refused.mjs).
import { hereKey, refusedStart, type RefusedStart } from "../../../cli/lib/contracts/start-place.mjs";
import { sameAgentCanonicalSpawn } from "@/lib/agents/agentCanonicalSpawn";
import { parseAgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { projectCanonicalAgentStopV1 } from "@/lib/agents/canonicalAgentStopLifecycle";
import { removeAgentProjectionDurably } from "@/lib/agents/durableAgentRemoval";
import { t } from "@/lib/i18n";
import type { DureBackendResponse } from "@/lib/ipc/dureBackend";
import { createDureAgentStopClient } from "@/lib/ipc/dureAgentStop";
import { asRecord } from "@/lib/payloadGuards";
import { chooseCloudPlace, cloudProvider, discardStart, tellNoParent } from "./cloudPlace";
import { keepNewAgentAttempt, type NewAgentAttempt, type PreparedNewAgent } from "./newAgentAttempt";
import type { StartNewAgentRequest } from "./newAgentDraft";
import { useStore } from "@/store";
import { cloudTaskLimit } from "./startPlaceNotice";
import { placeQuestion, placeStart } from "./startPlace";

/** Ends the agent that waited for the task in the cloud, so nothing can send
 * the task there any more. Its conversation stays in the history. */
async function endRefused({ agentId, operationId }: RefusedStart): Promise<boolean> {
	// One that failed before its first message has no session to stop.
	if (!(await discardStart(operationId))) {
		const client = createDureAgentStopClient({ profileId: "local" });
		const { receipt, routeAuthority } = await client.status(operationId);
		let stop = projectCanonicalAgentStopV1(receipt);
		// An older plan, or one that kept the agent, can't be applied any more.
		if (stop.kind !== "resume_apply" && stop.kind !== "forget_presentation")
			stop = projectCanonicalAgentStopV1(await client.preview(operationId, routeAuthority));
		if (
			(stop.kind === "resume_apply" || stop.kind === "pending_confirmation") &&
			stop.receipt.workspaceDisposition === "preserve"
		)
			stop = projectCanonicalAgentStopV1(await client.apply(stop.receipt, routeAuthority));
		if (stop.kind !== "forget_presentation") return false;
	}
	// The app may have listed it meanwhile. Its row goes with it.
	const spawn = { schemaVersion: 1, backendProfileId: "local", operationId } as const;
	await removeAgentProjectionDurably({
		agents: [{
			agentId,
			panelIds: [`agent:${agentId}`],
			applies: ({ canonicalSpawn }) => sameAgentCanonicalSpawn(canonicalSpawn, spawn),
		}],
	}).catch((cause: unknown) => console.warn("[New: a refused start's row stays]", cause));
	return true;
}

/** Why the cloud surely never took the task of a start whose place Dure
 * chose; undefined when Dure can't tell. */
export async function refusedThere(
	{ request, prepared }: NewAgentAttempt,
	{ result }: DureBackendResponse,
): Promise<RefusedStart | undefined> {
	const state = asRecord(result.receipt)?.state;
	if (prepared.chosenPlace?.kind !== "cloud" || (state !== "retry_required" && state !== "failed")) return;
	return refusedStart(await chooseCloudPlace(placeQuestion(request, prepared)));
}

/** The start that goes on here instead of `attempt`, kept in its place under
 * the key that always follows from the first one. `said` is why it can't yet:
 * the refused start isn't sent again either, which would overwrite why it was
 * refused. Undefined when Dure can't tell that it was refused. */
export async function goOnHere(
	attempt: NewAgentAttempt,
	answer: DureBackendResponse,
	prepare: (request: StartNewAgentRequest) => Promise<PreparedNewAgent>,
): Promise<{ next: NewAgentAttempt } | { said: string } | { proven: true } | undefined> {
	const refused = await refusedThere(attempt, answer);
	if (!refused) return;
	const { request, prepared } = attempt;
	const cloud = cloudProvider(request.provider)?.name ?? request.provider;
	const limited = refused.code === "cloud_task_limit";
	if (limited && (request.accountChoice !== "app_selected" || attempt.afterRefusal))
		return { said: cloudTaskLimit(refused.alternative, useStore.getState().accounts) };
	if (attempt.afterRefusal) return { proven: true };
	try {
		const here = { ...request, requestId: hereKey(request.requestId) };
		const local = await prepare(here);
		// The lead hears of the agent that has the task, not of this one's end.
		if (prepared.body.parentClaim) await tellNoParent(refused.operationId).catch(() => {});
		if (!(await endRefused(refused))) return { said: t("work.place.stays", { cloud }) };
		// Somebody may have sent the task there again before its agent ended.
		const confirmed = await refusedThere(attempt, answer);
		if (confirmed?.agentId !== refused.agentId || confirmed.operationId !== refused.operationId)
			return { said: t("work.place.sentAgain", { cloud }) };
		const login = parseAgentExecutionProfileV1(refused.executionProfile);
		const other = limited ? await placeStart(here, local) : undefined;
		const target = other?.body.executionProfile;
		const again = other?.chosenPlace?.kind === "cloud" && target?.kind === "credential_reference" &&
			target.credential_generation && (login?.kind !== "credential_reference" ||
				target.credential_generation !== login.credential_generation);
		const next: NewAgentAttempt = {
			schemaVersion: 1,
			request: here,
			afterRefusal: true,
			prepared: again ? other : {
				...local,
				chosenPlace: { kind: "here", why: {
					reason: "refused",
					code: refused.code,
					...(login?.kind === "credential_reference" ? { id: login.reference_id } : {}),
				} },
			},
			uncertain: false,
		};
		await keepNewAgentAttempt(next);
		return { next };
	} catch (cause) {
		console.warn("[New: a refused cloud start stays]", cause);
		return { said: t("work.place.stays", { cloud }) };
	}
}
