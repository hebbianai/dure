import { hmuxSessionDiagnosticDetail } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import type { HmuxSessionSummary } from "@/lib/ipc";
import type { HoverFact } from "@/lib/ui/hoverFacts";
import type { HmuxPaneHealthState } from "@/lib/terminal/terminalHealth";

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

/** What the chip's hover lists under its word. The chip itself says only
 *  that something is wrong; the session's name, class, host build, retirement
 *  policy and the whole health diagnostic — state, control-plane detail, reason,
 *  epoch and sequence receipts — stay here (Pinpoint report 2026-07-31). */
export function paneHealthFacts(input: {
	sessionLabel: string;
	metadata: HmuxSessionSummary | undefined;
	healthState: HmuxPaneHealthState;
	health: PaneHealthReceipts | undefined;
}): HoverFact[] {
	const { metadata, health } = input;
	const facts: [id: string, says: string | number | undefined, name?: string][] = [
		["session", input.sessionLabel],
		["class", metadata?.sessionClass],
		["host", metadata?.hostBuildVersion, "host"],
		[
			"retirement",
			metadata?.retirementPolicy && t("workspace.pane.autoCleanupOnLastClose"),
		],
		["state", input.healthState, "Hmux"],
		["diagnostic", hmuxSessionDiagnosticDetail(metadata)],
		["reason", health?.reason],
		["epoch", health?.terminalEpoch, "epoch"],
		["received", health?.receivedSequence, "received"],
		["presented", health?.presentedSequence, "presented"],
	];
	return facts.flatMap(([id, says, name]) => {
		if (!says) return [];
		return [name ? { id, label: name, value: String(says) } : { id, label: String(says) }];
	});
}
