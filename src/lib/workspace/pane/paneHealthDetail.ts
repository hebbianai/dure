import { hmuxSessionDiagnosticDetail } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import type { HmuxSessionSummary } from "@/lib/ipc";
import type { HoverFact } from "@/lib/ui/hoverFacts";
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
	/** What a person who reports the problem passes on, one line each. */
	readonly facts: readonly HoverFact[];
}

/** The chip itself says only that something is wrong; the state in a sentence,
 *  the reason, the session's name, type, host build and retirement policy, and
 *  the whole health diagnostic — control-plane detail, epoch and sequence
 *  receipts — stay here (Pinpoint report 2026-07-31). A reason that has words
 *  keeps the text it came as in a line of its own. */
export function paneHealthDetail(input: {
	chip: PaneHealthChip;
	sessionLabel: string;
	metadata: HmuxSessionSummary | undefined;
	health: PaneHealthReceipts | undefined;
}): PaneHealthDetail {
	const { chip, metadata, health } = input;
	const says = t(SAYS[chip]);
	const words = health?.reason && paneHealthReasonWords(health.reason);
	const facts: [id: string, says: string | number | undefined, name?: string][] = [
		["reason", words || health?.reason, t("workspace.health.field.reason")],
		["details", words && health?.reason, t("common.details")],
		["session", input.sessionLabel, t("workspace.paneInfo.field.sessionName")],
		[
			"class",
			metadata &&
				t(
					metadata.sessionClass === "managed"
						? "workspace.sessionClass.managed"
						: "workspace.sessionClass.standalone",
				),
			t("workspace.paneInfo.field.sessionClass"),
		],
		["host", metadata?.hostBuildVersion, t("workspace.paneInfo.field.hostBuild")],
		[
			"retirement",
			metadata?.retirementPolicy && t("workspace.pane.autoCleanupOnLastClose"),
		],
		["state", t(PANE_HEALTH_WORD[chip]), t("workspace.paneInfo.field.paneConnection")],
		[
			"diagnostic",
			hmuxSessionDiagnosticDetail(metadata),
			t("workspace.paneInfo.field.diagnostic"),
		],
		["epoch", health?.terminalEpoch, t("workspace.health.field.terminalEpoch")],
		["received", health?.receivedSequence, t("workspace.paneInfo.field.receivedSeq")],
		["presented", health?.presentedSequence, t("workspace.paneInfo.field.presentedSeq")],
	];
	return {
		says:
			chip === "connectionError"
				? `${says} ${t("workspace.health.connectionErrorStep", {
						reconnect: t("terminal.recovery.reconnect"),
						resume: t("terminal.recovery.resume"),
					})}`
				: says,
		facts: facts.flatMap(([id, value, label]) => {
			if (value === undefined || value === "") return [];
			// One line of text, not a column for the value: a reason or a build is
			// too long for that, and wraps with its label.
			return [
				{
					id,
					label: label
						? t("workspace.health.fact", { label, value: String(value) })
						: String(value),
				},
			];
		}),
	};
}
