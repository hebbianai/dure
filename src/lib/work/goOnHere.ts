// A task whose place Dure chose goes on here when the cloud surely never took
// it (#4429), as `dure run --cloud-if-possible` does (run-cloud-refused.mjs).
import { hereKey, refusedStart, type RefusedStart } from "../../../cli/lib/contracts/start-place.mjs";
import { sameAgentCanonicalSpawn } from "@/lib/agents/agentCanonicalSpawn";
import { parseAgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { projectCanonicalAgentStopV1 } from "@/lib/agents/canonicalAgentStopLifecycle";
import { removeAgentProjectionDurably } from "@/lib/agents/durableAgentRemoval";
import { t } from "@/lib/i18n";
import { dureBackendRefused, type DureBackendResponse } from "@/lib/ipc/dureBackend";
import { createDureAgentStopClient } from "@/lib/ipc/dureAgentStop";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { chooseCloudPlace, cloudProvider, discardStart, tellNoParent } from "./cloudPlace";
import { keepNewAgentAttempt, type NewAgentAttempt } from "./newAgentAttempt";
import type { PreparedNewAgent, StartNewAgentRequest } from "./newAgentDraft";
import { useStore } from "@/store";
import { launchAccountName } from "./launchAccountNotice";
import { cloudTaskLimit } from "./startPlaceNotice";
import { placeQuestion, placeStart, yesHolds } from "./startPlace";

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

/** A fresh reading of the original start, including on reopening New. */
export async function refusedThere(
	{ request, prepared }: NewAgentAttempt,
	{ result }: DureBackendResponse,
): Promise<RefusedStart | undefined> {
	const receipt = asRecord(result.receipt);
	if (receipt?.state !== "retry_required" && receipt?.state !== "failed") return;
	if (prepared.chosenPlace?.kind !== "cloud" &&
		(!request.cloud || asRecord(receipt.recovery)?.error_code !== "cloud_start_refused")) return;
	const refused = refusedStart(await chooseCloudPlace(placeQuestion(request, prepared)));
	if (refused && refused.operationId === receipt.operationId && refused.agentId === asRecord(receipt.plan)?.agentId)
		return refused;
}

export function otherLogin(attempt: NewAgentAttempt, refused?: RefusedStart): string | undefined {
	if (!attempt.request.cloud || attempt.afterRefusal || refused?.code !== "cloud_start_refused") return;
	const login = parseAgentExecutionProfileV1(refused.executionProfile);
	if (isDureDomainIdV1(refused.alternative) &&
		(login?.kind !== "credential_reference" || login.reference_id !== refused.alternative))
		return refused.alternative;
}

/** The refusal as it was, with another login to offer. */
interface StaysRefused {
	proven: true;
	alternative?: string;
}

/** The refused agent has ended and the chosen login can't take its task, so
 * New is free for another choice. `released` says so after the refusal. */
interface Released {
	released: string;
}

/** The start that goes on here instead of `attempt`, kept in its place under
 * the key that always follows from the first one. `said` is why it can't yet:
 * the refused start isn't sent again either, which would overwrite why it was
 * refused. Undefined when Dure can't tell that it was refused. */
export async function goOnHere(
	attempt: NewAgentAttempt,
	answer: DureBackendResponse,
	prepare: (request: StartNewAgentRequest) => Promise<PreparedNewAgent>,
	startOn?: string,
): Promise<{ next: NewAgentAttempt } | { said: string } | StaysRefused | Released | undefined> {
	const { request } = attempt;
	const cloud = cloudProvider(request.provider)?.name ?? request.provider;
	const refused = await refusedThere(attempt, answer);
	if (!refused) return startOn ? { said: t("work.place.sentAgain", { cloud }) } : undefined;
	const alternative = otherLogin(attempt, refused);
	if (!startOn && request.cloud) return { proven: true, alternative };
	const limited = refused.code === "cloud_task_limit";
	if (limited && (request.accountChoice !== "app_selected" || attempt.afterRefusal))
		return { said: cloudTaskLimit(refused.alternative, useStore.getState().accounts) };
	if (attempt.afterRefusal) return { proven: true };
	return followRefusal(attempt, answer, refused, prepare, cloud, startOn ? { login: startOn, offered: startOn === alternative } : undefined);
}

/** Both a task limit and a person's choice use one replacement key. Only
 * Dure's own choice may fall back to this computer. */
async function followRefusal(
	attempt: NewAgentAttempt,
	answer: DureBackendResponse,
	refused: RefusedStart,
	prepare: (request: StartNewAgentRequest) => Promise<PreparedNewAgent>,
	cloud: string,
	/** The login the person pressed. Its room can have gone since. */
	chosen?: { login: string; offered: boolean },
): Promise<{ next: NewAgentAttempt } | { said: string } | Released> {
	const { request, prepared } = attempt;
	const login = parseAgentExecutionProfileV1(refused.executionProfile);
	const elsewhere = (start: PreparedNewAgent) => {
		const target = start.body.executionProfile;
		return start.chosenPlace?.kind === "cloud" && target?.kind === "credential_reference" &&
			Boolean(target.credential_generation) && (!chosen || target.reference_id === chosen.login) &&
			(login?.kind !== "credential_reference" || target.credential_generation !== login.credential_generation);
	};
	try {
		const here: StartNewAgentRequest = {
			...request, requestId: hereKey(request.requestId),
			// The cloud never used a checkout picked before it, so it doesn't keep the task here now.
			...(chosen ? { accountId: chosen.login, accountChoice: "fixed", cloud: undefined, cloudIfPossible: true, checkouts: undefined } : {}),
		};
		const place = async (start: PreparedNewAgent) => placeStart(here, start, await yesHolds(prepared, start));
		const startThere = async () => {
			if (!chosen?.offered) return;
			const there = await place(await prepare(here));
			return elsewhere(there) ? there : undefined;
		};
		const there = await startThere().catch((cause: unknown) => {
			console.warn("[New: the other login can't take the task]", cause);
			return undefined;
		});
		const local = chosen ? undefined : await prepare(here);
		// The lead hears of the agent that has the task, not of this one's end.
		if (prepared.body.parentClaim) await tellNoParent(refused.operationId).catch(() => {});
		if (!(await endRefused(refused))) return { said: t("work.place.stays", { cloud }) };
		// Somebody may have sent the task there again before its agent ended.
		const confirmed = await refusedThere(attempt, answer);
		if (confirmed?.agentId !== refused.agentId || confirmed.operationId !== refused.operationId)
			return { said: t("work.place.sentAgain", { cloud }) };
		if (chosen && !there)
			return { released: t("work.cloud.cannotStartOn", {
				account: launchAccountName(chosen.login, "codex", useStore.getState().accounts) ?? chosen.login,
			}) };
		const other = there ?? (local && refused.code === "cloud_task_limit" ? await place(local).catch((cause: unknown) => {
			// Without the person's yes it goes on here instead of asking: its agent has ended.
			if (dureBackendRefused(cause, "cloud_task_private")) return undefined;
			throw cause;
		}) : undefined);
		const next: NewAgentAttempt = {
			schemaVersion: 1,
			request: here,
			afterRefusal: true,
			prepared: other && elsewhere(other) ? other : {
				...local!,
				chosenPlace: { kind: "here", why: {
					reason: "refused",
					code: refused.code,
					...(refused.detail ? { detail: refused.detail } : {}),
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
