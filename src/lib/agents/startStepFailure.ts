// The failed step a start's error carries (#2635). `startStepWords` words it.
import { providerShutdown } from "@/lib/agents/providerCatalog";
import { providerRefusal, startStepDetails, type StartStepFailure } from "@/lib/agents/startStepWords";
import { currentLang, t } from "@/lib/i18n";
import { asRecord } from "@/lib/payloadGuards";

/** The code of an error that says which step of a start failed. */
export const START_STEP_FAILED = "agent_run_stage_failed";

/** The failed step an error carries, if it is about one. */
export function startStepFailure(cause: unknown): StartStepFailure | undefined {
	const error = asRecord(cause);
	const details = asRecord(error?.details);
	if (error?.code !== START_STEP_FAILED) return providerRefusal(cause);
	if (typeof details?.errorCode !== "string") return undefined;
	const text = (value: unknown) => (typeof value === "string" && value ? value : undefined);
	return {
		stage: text(details.stage) ?? "",
		errorCode: details.errorCode,
		reasonCode: text(details.reasonCode),
		detail: text(details.detail),
		providerId: text(details.providerId),
		branch: text(details.branch),
		cloud: details.cloud === true,
		sameAccount: details.sameAccount === true,
		sentence: text(details.sentence),
	};
}

/** The step, the code and the evidence of a failed step, for a report; the code
 *  alone of a failure that says nothing else. Undefined for a failure with words
 *  of its own, which may come with help, such as an install guide. */
export function startFailureDetails(cause: unknown): string | undefined {
	const step = startStepFailure(cause);
	if (step) return startStepDetails(step);
	const error = asRecord(cause);
	if (typeof error?.code !== "string") return undefined;
	const wordless = error.message === error.code || error.message === t("agents.startFailure.general");
	return wordless ? error.code : undefined;
}

export function providerShutdownMessage(providerId?: string): string | undefined {
	const ended = providerShutdown(providerId, currentLang());
	return ended && t("agents.startFailure.providerShutdown", ended);
}

/** Legacy commands and SSH launches can start without a Run preview. */
export function requireActiveProvider(providerId: string): void {
	const message = providerShutdownMessage(providerId);
	if (message) throw Object.assign(new Error(message), { code: "provider_service_ended" });
}
