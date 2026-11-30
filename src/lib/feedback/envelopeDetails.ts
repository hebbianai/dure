// The rows a feedback dialog lists for what an envelope carries. Values are
// read off the envelope handed to submitFeedback, so the list cannot drift
// from what leaves the machine. The six environment values have one label
// family, `feedback.dialog.environment.*`, whichever dialog lists them.
import type { FeedbackEnvelope } from "@/lib/feedback/envelope";
import { t } from "@/lib/i18n";

export interface EnvelopeDetailRow {
	readonly label: string;
	readonly value: string;
}

/** The six environment values every envelope carries, in display order. */
export function envelopeEnvironmentRows(
	env: FeedbackEnvelope["env"],
): EnvelopeDetailRow[] {
	return [
		{ label: t("feedback.dialog.environment.os"), value: env.os },
		{ label: t("feedback.dialog.environment.arch"), value: env.arch },
		{ label: t("feedback.dialog.environment.locale"), value: env.locale },
		{ label: t("feedback.dialog.environment.window"), value: env.window },
		{ label: t("feedback.dialog.environment.app"), value: env.app },
		{ label: t("feedback.dialog.environment.channel"), value: env.channel },
	];
}
