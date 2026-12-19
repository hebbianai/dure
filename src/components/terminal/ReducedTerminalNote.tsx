import { TerminalEdgeNote } from "@/components/terminal/TerminalEdgeNote";
import { t } from "@/lib/i18n";
import {
	dismissReducedTerminalNote,
	REDUCED_TERMINAL_NOTE_HEIGHT_PX,
} from "@/lib/terminal/geometry/terminalCellLimit";

/** Says that the terminal is drawn smaller, in the room it leaves free at the
 * pane's lower edge. Not docked: a docked message keeps the terminal's height
 * when the pane gets smaller, and this one can stay for as long as the
 * session. */
export function ReducedTerminalNote({ surfaceId }: { surfaceId: string }) {
	return (
		<div
			data-slot="reduced-terminal-note"
			className="absolute inset-x-0 bottom-0 z-10 overflow-y-auto border-t border-glass-hairline bg-surface-terminal px-3 py-0.5"
			style={{ maxHeight: REDUCED_TERMINAL_NOTE_HEIGHT_PX }}
		>
			<TerminalEdgeNote
				text={t("terminal.chrome.smallerThanPane")}
				onClose={() => dismissReducedTerminalNote(surfaceId)}
			/>
		</div>
	);
}
