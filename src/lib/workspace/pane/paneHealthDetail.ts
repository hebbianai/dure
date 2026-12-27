import { hmuxSessionDiagnosticDetail } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import type { HmuxSessionSummary } from "@/lib/ipc";
import type { HoverFact, HoverFactGroup } from "@/lib/ui/hoverFacts";
import type { PaneHealthChip } from "@/lib/workspace/pane/paneHealthChip";
import { paneHealthReasonWords } from "@/lib/workspace/pane/paneHealthReason";

/** The label a pane gives its Hmux session: its name, else its id. */
export function hmuxPaneSessionLabel(
	sessionName: string | undefined,
	sessionId: string | undefined,
): string {
	return sessionName || (sessionId ? `Hmux ${sessionId}` : "Hmux");
}

/** The receipts the pane's health observation carries beside its state. */
export interface PaneHealthReceipts {
	readonly reason?: string;
	readonly terminalEpoch?: string | number;
	readonly receivedSequence?: string | number;
	readonly presentedSequence?: string | number;
}

/** The chip's one word for each state. */
export const PANE_HEALTH_WORD = {
	connectionError: "workspace.health.connectionError",
	notResponding: "workspace.health.notResponding",
	recovering: "workspace.health.recovering",
} as const satisfies Record<PaneHealthChip, string>;

/** What each state means, and no more: in none of them is it known whether the
 * program in the session still runs. */
const SAYS = {
	connectionError: "workspace.health.connectionErrorSays",
	notResponding: "workspace.health.notRespondingSays",
	recovering: "workspace.health.recoveringSays",
} as const satisfies Record<PaneHealthChip, string>;

/** What the chip's hover says. */
export interface PaneHealthDetail {
	/** The state in one sentence, then what the person can do, if anything. */
	readonly says: string;
	/** The reason; then what a person who reports the problem passes on, one
	 * line each, the codes last. */
	readonly groups: readonly HoverFactGroup[];
}

/** The chip itself says only that something is wrong; the state in a sentence,
 *  the reason, the session's name, type, host build and retirement policy, and
 *  the whole health diagnostic — control-plane detail, epoch and sequence
 *  receipts — stay here (Pinpoint report 2026-07-31). A reason that has words
 *  keeps the text it came as in a line of its own, with the other codes. */
export function paneHealthDetail(input: {
	chip: PaneHealthChip;
	sessionLabel: string;
	metadata: HmuxSessionSummary | undefined;
	health: PaneHealthReceipts | undefined;
}): PaneHealthDetail {
	const { chip, metadata, health } = input;
	const says = t(SAYS[chip]);
	const words = health?.reason && paneHealthReasonWords(health.reason);
	// One line of text, not a column for the value: a reason or a build is too
	// long for that, and wraps with its label.
	const fact = (
		id: string,
		value: string | number | undefined,
		label?: string,
	): HoverFact[] =>
		value === undefined || value === ""
			? []
			: [
					{
						id,
						label: label
							? t("workspace.health.fact", { label, value: String(value) })
							: String(value),
					},
				];
	const code = (...of: Parameters<typeof fact>) =>
		fact(...of).map((one) => ({ ...one, code: true }));
	const reasonLabel = t("workspace.health.field.reason");
	const groups = [
		words
			? fact("reason", words, reasonLabel)
			: code("reason", health?.reason, reasonLabel),
		[
			...fact("session", input.sessionLabel, t("workspace.paneInfo.field.sessionName")),
			...fact(
				"class",
				metadata &&
					t(
						metadata.sessionClass === "managed"
							? "workspace.sessionClass.managed"
							: "workspace.sessionClass.standalone",
					),
				t("workspace.paneInfo.field.sessionClass"),
			),
			...fact("host", metadata?.hostBuildVersion, t("workspace.paneInfo.field.hostBuild")),
			...fact(
				"retirement",
				metadata?.retirementPolicy && t("workspace.pane.autoCleanupOnLastClose"),
			),
			...fact("state", t(PANE_HEALTH_WORD[chip]), t("workspace.paneInfo.field.paneConnection")),
			...fact("epoch", health?.terminalEpoch, t("workspace.health.field.terminalEpoch")),
			...fact("received", health?.receivedSequence, t("workspace.paneInfo.field.receivedSeq")),
			...fact("presented", health?.presentedSequence, t("workspace.paneInfo.field.presentedSeq")),
			...code("details", words && health?.reason, t("common.details")),
			...code(
				"diagnostic",
				hmuxSessionDiagnosticDetail(metadata),
				t("workspace.paneInfo.field.diagnostic"),
			),
		],
	];
	return {
		says:
			chip === "connectionError"
				? `${says} ${t("workspace.health.connectionErrorStep", {
						reconnect: t("terminal.recovery.reconnect"),
						resume: t("terminal.recovery.resume"),
					})}`
				: says,
		groups: groups.filter((facts) => facts.length > 0).map((facts) => ({ facts })),
	};
}
