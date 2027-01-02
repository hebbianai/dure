import {
	CHOOSE_PLACE,
	UNSAID,
	type ChosenPlace,
	type StartPlaceWhy,
} from "../../../cli/lib/contracts/start-place.mjs";
import { parseAgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { computeTextDigest } from "@/lib/agents/promptIdentity";
import { listOf, t } from "@/lib/i18n";
import { DureBackendRequestError, dureBackendCapabilityMissing, dureBackendRefused } from "@/lib/ipc/dureBackend";
import { checkCloudTask, chooseCloudPlace, cloudProvider, startCloud } from "./cloudPlace";
import { privateDetailOnLine } from "./privateDetails";
import { chosenCheckout } from "./newAgentCheckout";
import type { PreparedNewAgent, StartNewAgentRequest } from "./newAgentDraft";

const here = (why: StartPlaceWhy): ChosenPlace => ({ kind: "here", why });

/** The person's picks that only a computer can follow. */
function pickedForHere(request: StartNewAgentRequest): string[] {
	const checkout = chosenCheckout(request);
	return [
		request.model && "model",
		request.effort && "effort",
		request.permission !== "inherit" && "permissions",
		(checkout.kind !== "new" || checkout.baseBranch) && "branch",
	].filter((pick): pick is string => Boolean(pick));
}

/** The person picked no place, so only their choice for the repository sends
 * this start to the cloud, as that choice is when it starts. */
const onlyIfChosen = ({ cloudIfPossible, cloudSetFor }: StartNewAgentRequest) =>
	!cloudIfPossible || cloudSetFor !== undefined;

/** What the cloud would see, by kind and line: neither the rejected words nor
 * the backend's message. Undefined for any other failure. */
export function privateTask(request: StartNewAgentRequest, cause: unknown): string | undefined {
	if (!(cause instanceof DureBackendRequestError) || cause.code !== "cloud_task_private") return;
	const cloud = cloudProvider(request.provider)?.name ?? request.provider;
	const facts = cause.findings;
	if (!facts?.length) return t("work.cloud.checkTask", { cloud });
	const shown = facts.slice(0, 3).map(({ kind, line }) => privateDetailOnLine(kind, line));
	if (facts.length > shown.length)
		shown.push(t("work.cloud.detail.more", { count: facts.length - shown.length }));
	return t("work.cloud.checkDetails", { cloud, details: listOf(shown) });
}

export class CloudTaskQuestion extends Error {}

/** Only a hand-picked cloud can ask. */
export function taskQuestion(request: StartNewAgentRequest, cause: unknown) {
	const words = request.cloud || !onlyIfChosen(request) ? privateTask(request, cause) : undefined;
	return words === undefined ? undefined : new CloudTaskQuestion(words);
}

/** Whether the person's yes to `attempt` holds for `next`: the same words of
 * the same project for the same provider, on whichever login. */
export async function yesHolds(attempt: PreparedNewAgent, next: PreparedNewAgent): Promise<boolean> {
	const { confirmedPromptDigest, providerId, place } = attempt.body;
	const folder = (at: typeof place) => (at.kind === "folder" ? at.path : undefined);
	return confirmedPromptDigest !== undefined && folder(place) !== undefined &&
		folder(next.body.place) === folder(place) && next.body.providerId === providerId &&
		confirmedPromptDigest === await computeTextDigest(next.body.note);
}

/** What the backend is asked about a start's place. Asked again with the same
 * key, it also says whether the cloud refused that start. */
export function placeQuestion(request: StartNewAgentRequest, { body }: PreparedNewAgent): Record<string, unknown> {
	return {
		schemaVersion: 1,
		idempotencyKey: body.idempotencyKey,
		providerId: body.providerId,
		executionProfile: body.executionProfile,
		accountFixed: request.accountChoice !== "app_selected",
		...(body.parentClaim ? { parentClaim: body.parentClaim } : {}),
		place: body.place,
		...(onlyIfChosen(request) ? { onlyIfChosen: true } : {}),
	};
}

/** Asks this computer's backend once, before anything starts. A check that
 * fails is no reason not to start: the task runs here. */
async function choosePlace(
	request: StartNewAgentRequest,
	prepared: PreparedNewAgent,
	confirmed: boolean,
): Promise<ChosenPlace> {
	if (request.files.length) return here({ reason: "files" });
	const picked = pickedForHere(request);
	if (picked.length) return here({ reason: "picked", picked });
	try {
		const question = placeQuestion(request, prepared);
		const place = await chooseCloudPlace(confirmed ? question : { ...question, note: prepared.body.note });
		const unreadable =
			place?.kind === "cloud" &&
			place.executionProfile !== undefined &&
			!parseAgentExecutionProfileV1(place.executionProfile);
		return place && !unreadable ? place : here({ reason: "backend" });
	} catch (cause) {
		if (dureBackendRefused(cause, "cloud_task_private")) throw cause;
		return here({
			reason: dureBackendCapabilityMissing(cause, CHOOSE_PLACE) ? "backend" : "unchecked",
		});
	}
}

/** The start on the place Dure chose, with the login that was checked for it. */
export async function placeStart(
	request: StartNewAgentRequest,
	prepared: PreparedNewAgent,
	sendAnyway = false,
): Promise<PreparedNewAgent> {
	// Auto and a manual login from its refusal stay on the computer shown.
	if (request.autoProvider || request.manualLogin) return prepared;
	const confirmed = sendAnyway && Boolean(request.cloud || !onlyIfChosen(request));
	const confirm = async (start: PreparedNewAgent) => confirmed ? {
		...start, body: { ...start.body, confirmedPromptDigest: await computeTextDigest(start.body.note) },
	} : start;
	if (request.cloud) {
		if (confirmed) return confirm(prepared);
		await checkCloudTask({ ...placeQuestion(request, prepared), note: prepared.body.note });
		return prepared;
	}
	const lasting = onlyIfChosen(request);
	if (
		lasting &&
		(request.placeChosen ||
			request.hostId ||
			!cloudProvider(request.provider)?.decidable ||
			prepared.body.place.kind === "no_project")
	)
		return prepared;
	const chosenPlace = await choosePlace(request, prepared, confirmed);
	if (
		lasting &&
		chosenPlace.kind === "here" &&
		(request.cloudSetFor === undefined
			? UNSAID.has(chosenPlace.why.reason)
			: chosenPlace.why.reason === "not_chosen")
	)
		return chosenPlace.why.reason === "not_chosen"
			? { ...prepared, cloudOffer: placeQuestion(request, prepared) }
			: prepared;
	if (chosenPlace.kind === "here") return { ...prepared, chosenPlace };
	const login = parseAgentExecutionProfileV1(chosenPlace.executionProfile);
	return confirm({
		...prepared,
		chosenPlace,
		body: {
			...prepared.body,
			worktree: { ...startCloud(request, chosenPlace) },
			...(login ? { executionProfile: login } : {}),
		},
	});
}
