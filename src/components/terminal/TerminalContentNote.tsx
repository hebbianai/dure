import { DockedSessionMessage } from "@/components/terminal/SessionRegion";
import { TerminalEdgeNote } from "@/components/terminal/TerminalEdgeNote";
import { t } from "@/lib/i18n";
import { dismissTerminalContentNote } from "@/lib/terminal/presentation/terminalContentNote";

/** Says that the screen is shown without some colors or links. Docked, because
 * the terminal fills the pane: making room in it would resize the program's
 * screen, and the screen is what decides whether the line is there. */
export function TerminalContentNote({ surfaceId }: { surfaceId: string }) {
	return (
		<DockedSessionMessage>
			<TerminalEdgeNote
				text={t("terminal.chrome.contentReduced")}
				onClose={() => dismissTerminalContentNote(surfaceId)}
			/>
		</DockedSessionMessage>
	);
}
