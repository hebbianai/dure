import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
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
 * wrote it and its first words, or that it is gone. The same line stands
 * in the box while the reply is written and above the reply once sent, and
 * a press on it goes to that message. */
export function TeamMessageQuote({
	quote,
	authorName,
	onGo,
	className,
}: {
	quote: MessageQuote;
	/** Who wrote it, where no team source is there to say: the quick message
	 * box (#3098) is told the name with the quote. */
	authorName?: string;
	/** Goes to the message quoted. */
	onGo(): void;
	className?: string;
}) {
	const source = useOptionalTeamChannels();
	const gone = quote.is !== "words";
	const said = gone
		? t(GONE[quote.is])
		: t("team.message.quote", {
				name: nameInWords(authorName ?? (source ? principalName(source.snapshot.directory, quote.author) : undefined)),
				words: quote.words,
			});
	return (
		<button
			type="button"
			data-slot="team-quote"
			title={said}
			onClick={onGo}
			className={cn(
				// Room after the last letter, for the ring and a slanted one.
				"-my-0.5 block min-w-0 truncate rounded-r-sm border-l-2 border-foreground/20 py-0.5 pr-1.5 pl-2 text-left text-meta text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50",
				gone && ITALIC_CLASS,
				className,
			)}
		>
			{said}
		</button>
	);
}
