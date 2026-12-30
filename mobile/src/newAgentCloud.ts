/** The cloud in New, where the person chose it for a project on their computer
 * (#4429). The phone names it and never sets it; the computer decides at Send. */
import { cloudTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { startStepDetails } from "@/lib/agents/startStepWords";
import { asRecord } from "@/lib/payloadGuards";
import { currentLanguage, t } from "./i18n";
import type { NewDraft, NewFailure, NewOffer, NewResult } from "./newAgent";
import type { NewTrouble } from "./newAgentTrouble";

const CLOUDS: Readonly<Record<string, string>> = { claude: "Claude Cloud", codex: "Codex Cloud" };
export const cloudName = (providerId = ""): string => CLOUDS[providerId] ?? providerId;

/** The cloud that this draft's task may use, if its project has one. */
export function draftCloud(
	{ place }: NewDraft,
	offer: NewOffer | undefined,
	providerId: string | undefined,
): string | undefined {
	return place.kind === "project" && offer?.cloudProjects?.includes(place.projectId)
		? CLOUDS[providerId ?? ""]
		: undefined;
}

const PICKS = { model: "model", effort: "effort", permissionOverride: "permissions" } as const;

/** Why `cloud` can't take the task as it is set, if so. */
export function cloudBlocked(draft: NewDraft, cloud: string): string | undefined {
	const picks = (Object.keys(PICKS) as (keyof typeof PICKS)[])
		.filter((pick) => draft[pick] !== undefined)
		.map((pick) => t(`new.cloud.pick.${PICKS[pick]}`));
	if (!picks.length) return undefined;
	return t("new.cloud.picked", { cloud, picks: new Intl.ListFormat(currentLanguage()).format(picks) });
}

/** Codex's own words stand open above the note. A longer line would push the
 * buttons off a narrow phone; the details below have it whole. */
const QUOTED = 200;
function quote(line: string): string {
	const characters = Array.from(line);
	return characters.length > QUOTED ? `${characters.slice(0, QUOTED - 1).join("").trimEnd()}…` : line;
}

/** The next step that Dure's own words name for a cloud's code. */
export function cloudStep(code = "", detail?: string | null): string | undefined {
	const step = code === "cloud_turn_failed" ? undefined : cloudTurnFailure(code, detail && quote(detail));
	return step && t(step.key, step.vars);
}

const inCloud = ({ receipt }: NewResult) => asRecord(receipt?.plan.request.worktree)?.kind === "cloud";

function refusal(code: string, cloud: string, account: string | undefined): string {
	const why = { cloud_usage_limit: "limit", cloud_rate_limit: "rate", cloud_task_limit: "tasks" }[code];
	if (why) return t(`new.cloud.${why}${account === undefined ? "Own" : ""}`, { cloud, account: account ?? "" });
	// The cloud was never asked while a step is missing.
	const step = cloudStep(code);
	return step ? [t("talk.place.why.setup", { cloud }), step].join(" ") : t("new.cloud.refused", { cloud });
}

/** The computer can't prove any more that the cloud has nothing of the task. */
export const UNPROVEN = "agent_spawn_cloud_unproven";

/** Whether the task of `attempt` may be in the cloud: New lets go of the note,
 * and nothing here sends it again. */
export const mayBeThere = (result: NewResult | undefined, failure: NewFailure | undefined): boolean =>
	failure?.code === UNPROVEN || (!!result && result.cloudRefused === undefined && !!cloudTrouble(result));

/** Codes of a first message that say nothing about where it is. */
const UNANSWERED: ReadonlySet<string | undefined> = new Set([undefined, "agent_conversation_turn_unconfirmed", "cloud_turn_failed"]);

/** What New says of a start that failed on its way to the cloud. Without the
 * computer's proof that nothing arrived, the task may be there. */
export function cloudTrouble(result: NewResult): NewTrouble | undefined {
	const { receipt, cloudRefused, placeNotice } = result;
	if (!receipt || !inCloud(result) || !["retry_required", "failed"].includes(receipt.state)) return undefined;
	const { recovery } = receipt;
	const cloud = cloudName(receipt.plan.request.providerId);
	const code = recovery?.error_code ?? undefined;
	const unknown = t(UNANSWERED.has(code) ? "new.cloud.unanswered" : "new.cloud.unknown", { cloud });
	return {
		next: code === "cloud_start_refused"
			? cloudStep(code, recovery?.error_detail)!
			: cloudRefused !== undefined
			? refusal(cloudRefused, cloud, placeNotice?.account)
			: code === "cloud_task_limit" ? [refusal(code, cloud, placeNotice?.account), unknown].join(" ") : unknown,
		details: startStepDetails({
			stage: recovery?.stage ?? "",
			errorCode: code ?? receipt.terminalCode ?? "",
			detail: recovery?.error_detail,
		}) || undefined,
	};
}
