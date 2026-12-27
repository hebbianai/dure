// A task whose place Dure chose goes on here when the cloud surely never took
// it (#4429), as `dure run --cloud-if-possible` does (run-cloud-refused.mjs).
import { hereKey, refusedStart, type RefusedStart } from "../../../cli/lib/contracts/start-place.mjs";
import { parseAgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { projectCanonicalAgentStopV1 } from "@/lib/agents/canonicalAgentStopLifecycle";
import type { DureBackendResponse } from "@/lib/ipc/dureBackend";
import { createDureAgentStopClient } from "@/lib/ipc/dureAgentStop";
import { asRecord } from "@/lib/payloadGuards";
import { chooseCloudPlace, tellNoParent } from "./cloudPlace";
import { keepNewAgentAttempt, type NewAgentAttempt, type PreparedNewAgent } from "./newAgentAttempt";
import type { StartNewAgentRequest } from "./newAgentDraft";
import { placeQuestion } from "./startPlace";

/** Ends the agent that waited for the task in the cloud. Its conversation
 * stays in the history, and nothing can send the task there any more. */
async function endRefused({ operationId }: RefusedStart): Promise<boolean> {
	const client = createDureAgentStopClient({ profileId: "local" });
	const { receipt, routeAuthority } = await client.status(operationId);
	let stop = projectCanonicalAgentStopV1(receipt);
	if (stop.kind === "absent")
		stop = projectCanonicalAgentStopV1(await client.preview(operationId, routeAuthority));
	if (stop.kind === "resume_apply" || stop.kind === "pending_confirmation")
		stop = projectCanonicalAgentStopV1(await client.apply(stop.receipt, routeAuthority));
	return stop.kind === "forget_presentation";
}

/** The start that goes on here instead of `attempt`, kept in its place under
 * the key that always follows from the first one. "stays" when the cloud
 * refused the task but it can't go on here yet: it must not be sent there
 * again either, which would overwrite why it was refused. Undefined when Dure
 * can't tell that it was refused. */
export async function goOnHere(
	{ request, prepared }: NewAgentAttempt,
	{ result }: DureBackendResponse,
	prepare: (request: StartNewAgentRequest) => Promise<PreparedNewAgent>,
): Promise<NewAgentAttempt | "stays" | undefined> {
	const state = asRecord(result.receipt)?.state;
	if (prepared.chosenPlace?.kind !== "cloud" || (state !== "retry_required" && state !== "failed")) return;
	const ask = async () => refusedStart(await chooseCloudPlace(placeQuestion(request, prepared)));
	const refused = await ask();
	if (!refused) return;
	try {
		const next = { ...request, requestId: hereKey(request.requestId) };
		const local = await prepare(next);
		// The lead hears of the agent that has the task, not of this one's end.
		if (prepared.body.parentClaim) await tellNoParent(refused.operationId).catch(() => {});
		// Somebody may have sent the task there again before its agent ended.
		if (!(await endRefused(refused)) || !(await ask())) return "stays";
		const login = parseAgentExecutionProfileV1(refused.executionProfile);
		const attempt: NewAgentAttempt = {
			schemaVersion: 1,
			request: next,
			prepared: {
				...local,
				chosenPlace: { kind: "here", why: {
					reason: "refused",
					code: refused.code,
					...(login?.kind === "credential_reference" ? { id: login.reference_id } : {}),
				} },
			},
			uncertain: false,
		};
		await keepNewAgentAttempt(attempt);
		return attempt;
	} catch (cause) {
		console.warn("[New: a refused cloud start stays]", cause);
		return "stays";
	}
}
