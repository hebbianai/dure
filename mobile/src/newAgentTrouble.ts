/** What New says of a start that needs the person, with its facts behind a fold. */
import { privateFindings } from "../../cli/lib/contracts/start-place.mjs";
import { asRecord } from "@/lib/payloadGuards";
import { givingMessage } from "@/lib/work/startOutcome";
import { FOLDER_WAITING, providerRefusal, startStepDetails, startStepSentence } from "@/lib/agents/startStepWords";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import { element, glyph } from "./dom";
import { currentLanguage, t } from "./i18n";
import { UNPROVEN } from "./newAgentCloud";
import { inProgress, type NewFailure, type NewOffer, type NewResult } from "./newAgent";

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

/** A refusal can arrive before the computer has a receipt to send. */
export function newAgentRefusal(
	error: NewFailure,
	computer: string,
	providerId?: string,
	accounts?: NewOffer["accounts"],
	context?: { readonly project?: string; readonly account?: string },
): NewTrouble {
	if (error.code === "project_accounts_not_allowed") {
		return {
			next: t("new.projectAccounts.notAllowed", {
				account: context?.account || t("new.providerDefault"),
				project: context?.project || t("new.project"),
			}),
		};
	}
	if (error.code === "project_accounts_unreadable") {
		return {
			next: t("new.projectAccounts.unreadable", {
				computer,
				project: context?.project || t("new.project"),
			}),
		};
	}
	if (error.code === "cloud_task_private") {
		const [first] = privateFindings(asRecord(error.details)?.findings);
		// Elsewhere these words continue a sentence. Here they are one.
		const why = first && t(`talk.place.why.${first.kind}`);
		return { next: why ? why.charAt(0).toUpperCase() + why.slice(1) : t("new.cloud.notSent") };
	}
	if (error.code === "cloud_task_limit") {
		const alternative = asRecord(error.details)?.alternative;
		const other = accounts?.find(({ executionProfile: login }) =>
			login.kind === "credential_reference" && login.reference_id === alternative);
		const limit = t("work.cloud.taskLimit");
		return { next: other && other.label !== alternative
			? [limit, t("work.cloud.loginWithRoom", { account: other.label })].join(" ")
			: limit };
	}
	if (error.code === UNPROVEN) return { next: t("new.cloud.sentAgain") };
	const step = providerRefusal(error);
	// An older computer may have sent an explanation with no details at all.
	// The sentences name the computer, so they need one.
	if (!step || !computer || (error.details === undefined && error.message !== error.code)) return { next: error.message };
	return { next: startStepSentence({ ...step, providerId: step.providerId ?? providerId }, computer, t, currentLanguage()), details: startStepDetails(step) };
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
			said: startStepSentence(step, computer, t, currentLanguage()),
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
