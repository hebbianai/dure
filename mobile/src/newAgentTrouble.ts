/** What New says of a start that needs the person, with its facts behind a fold. */
import { asRecord } from "@/lib/payloadGuards";
import { givingMessage } from "@/lib/work/startOutcome";
import { FOLDER_WAITING, startStepDetails, startStepSentence } from "@/lib/agents/startStepWords";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import { inProgress, type NewResult } from "./newAgent";

export interface NewTrouble {
	/** What failed, where the computer said so. It may end with a folder. */
	said?: string;
	next: string;
	/** The start waits for the person's answer about its folder, by this id. */
	folderQuestion?: string;
	/** The computer starts the agent. */
	starting?: true;
	/** The step, the code and the evidence, for a report. */
	details?: string;
}

/** `computer` is the name of the computer the agent was to start on. */
export function newAgentTrouble(
	receipt: NonNullable<NewResult["receipt"]>,
	computer: string,
): NewTrouble {
	const { recovery, terminalCode, plan } = receipt;
	const next = t("new.runBlocked");
	const code = recovery?.error_code ?? terminalCode ?? undefined;
	if (receipt.state === "retry_required" && recovery?.error_code) {
		const { providerId, worktree } = plan.request;
		const place = asRecord(worktree);
		const step = {
			stage: recovery.stage ?? "",
			errorCode: recovery.error_code,
			detail: recovery.error_detail,
			providerId,
			branch:
				place?.kind === "dedicated" && typeof place.branch === "string"
					? place.branch
					: undefined,
			// A kept start keeps its account.
			sameAccount: true,
		};
		// Nothing failed: Home asks about the folder, as the computer does.
		if (step.errorCode === FOLDER_WAITING) return { next: t("new.folderWaiting"), folderQuestion: receipt.operationId };
		return {
			said: startStepSentence(step, computer, t),
			next,
			details: startStepDetails(step),
		};
	}
	return {
		said: terminalCode ? t("agents.startFailure.general") : undefined,
		next,
		details: [code, recovery?.error_detail].filter(Boolean).join("\n") || undefined,
	};
}

/** What New says of a start whose conversation it can't open yet. */
export function startNotice(receipt: NewResult["receipt"], computer: string): NewTrouble {
	return receipt && !inProgress(receipt) && !givingMessage(receipt)
		? newAgentTrouble(receipt, computer)
		: { next: t("new.pending"), starting: true };
}

/** The facts of `trouble` behind a fold that stays as the person left it. */
export function troubleDetails(
	facts: string,
	open: boolean,
	toggled: (open: boolean) => void,
): HTMLElement {
	const details = element("details", "new-agent__details");
	const summary = element("summary", undefined, t("new.errorDetails"));
	summary.append(" ", glyph(iconChevronRight, 12, "new-agent__details-chevron"));
	details.append(summary, element("pre", undefined, facts));
	details.open = open;
	details.addEventListener("toggle", () => toggled(details.open));
	return details;
}
