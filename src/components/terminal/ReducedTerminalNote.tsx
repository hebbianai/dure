import { X } from "lucide-react";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import {
	dismissReducedTerminalNote,
	REDUCED_TERMINAL_NOTE_HEIGHT_PX,
} from "@/lib/terminal/geometry/terminalCellLimit";

/** One muted line at the pane's lower edge, in the room the smaller terminal
 * leaves free. Not docked: a docked message keeps the terminal's height when
 * the pane gets smaller, and this one can stay for as long as the session. The
 * close button follows the sentence: the pane's far edge is thousands of pixels
 * away. */
export function ReducedTerminalNote({ surfaceId }: { surfaceId: string }) {
	return (
		<div
			data-slot="reduced-terminal-note"
			className="absolute inset-x-0 bottom-0 z-10 flex items-center gap-3 overflow-y-auto border-t border-glass-hairline bg-surface-terminal px-3"
			style={{ maxHeight: REDUCED_TERMINAL_NOTE_HEIGHT_PX }}
		>
			<p
				role="status"
				className="min-w-0 py-1.5 text-xs leading-4 text-muted-foreground"
			>
				{t("terminal.chrome.smallerThanPane")}
			</p>
			<IconButton
				title={t("common.close")}
				onClick={() => dismissReducedTerminalNote(surfaceId)}
			>
				<X />
			</IconButton>
		</div>
	);
}
