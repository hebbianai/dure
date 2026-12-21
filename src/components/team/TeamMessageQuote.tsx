import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { t } from "@/lib/i18n";
import type { MessageQuote } from "@/lib/team/messageQuote";
import { nameInWords } from "@/lib/team/principalLine";
import { principalName } from "@/lib/team/teamModel";
import { ITALIC_CLASS } from "@/lib/ui/uprightItalic";
import { cn } from "@/lib/utils";

/** What a quote says of a message that has no words to show any more. */
const GONE = {
	deleted: "team.message.deleted",
	removed: "team.message.removed",
	earlier: "team.message.quoteEarlier",
} as const;

/** The message a reply answers, in one line with a rule before it: who
 * wrote it and its first words, or that it is gone. `words` puts them in
 * other words, as the box does while the reply is written. */
export function TeamMessageQuote({
	quote,
	words,
	className,
}: {
	quote: MessageQuote;
	words?: (quoted: string) => string;
	className?: string;
}) {
	const { snapshot } = useTeamChannels();
	const gone = quote.is !== "words";
	const said = gone
		? t(GONE[quote.is])
		: (words?.(quote.words) ??
			t("team.message.quote", {
				name: nameInWords(principalName(snapshot.directory, quote.author)),
				words: quote.words,
			}));
	return (
		<p
			data-slot="team-quote"
			title={said}
			className={cn(
				"m-0 min-w-0 truncate border-l-2 border-foreground/20 pl-2 text-meta text-muted-foreground",
				gone && ITALIC_CLASS,
				className,
			)}
		>
			{said}
		</p>
	);
}
