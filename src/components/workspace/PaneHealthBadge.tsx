import { TriangleAlert } from "lucide-react";
import { DureLoader } from "@/components/ui/dure-loader";
import { HoverFacts } from "@/components/ui/hover-facts";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import type { PaneHealthChip } from "@/lib/workspace/pane/paneHealthChip";
import {
	PANE_HEALTH_WORD,
	type PaneHealthDetail,
} from "@/lib/workspace/pane/paneHealthDetail";

/** What is wrong with the pane's connection, in its header. The session's name
 * and policy are noise there (Pinpoint report 2026-07-31): the whole
 * diagnostic is in the hover.
 *
 * The pane's title says which pane this is, so below 460px the word gives way
 * to it and only the glyph stays, bare like the header's git warning. At that
 * width the longest word ("Erreur de connexion") still leaves the title about
 * 100px; a narrow pane needs the frame's few pixels too, all but a gap to the
 * glyph that may stand before it. The word is always there for a screen reader,
 * and the hover leads with the same state in a sentence. */
export function PaneHealthBadge({
	chip,
	detail,
}: {
	chip: PaneHealthChip;
	detail: PaneHealthDetail;
}) {
	const word = t(PANE_HEALTH_WORD[chip]);
	return (
		// Our badge geometry (h22, r8) on an opaque achromatic face. A failure is a
		// sentence plus a glyph, never a coloured fill.
		<Titled
			// As wide as the facts below it, and it wraps like them.
			title={<span className="block max-w-64">{detail.says}</span>}
			description={<HoverFacts groups={detail.groups} />}
		>
			<span className="flex h-[22px] max-w-40 shrink-0 items-center gap-2 truncate rounded-md border border-glass-hairline bg-glass-pane px-2 text-meta leading-4 font-medium text-muted-foreground @max-[460px]/pane-chrome:border-0 @max-[460px]/pane-chrome:bg-transparent @max-[460px]/pane-chrome:pr-0 @max-[460px]/pane-chrome:pl-1">
				{/* The 5px dot belongs to session activity; inside a chip it would
				    blur that vocabulary. A hard problem reads as a warning glyph, a
				    transient one as a spinner. */}
				{chip === "recovering" ? (
					<DureLoader decorative className="shrink-0" />
				) : (
					<TriangleAlert className="size-3 shrink-0 text-status-error" />
				)}
				<span className="@max-[460px]/pane-chrome:sr-only">{word}</span>
			</span>
		</Titled>
	);
}
