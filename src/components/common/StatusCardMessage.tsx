import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** Lines what a status card says up with the inside of its agent's row. The
 * narrowest cards give that room to the words, so fewer of them break. */
export const STATUS_CARD_INSET = "px-3 @max-[120px]:px-0";

/** What a pane's status card says below its agent's row when there is more to
 * say than how to get the live view back: one line of text, and what a person
 * can do about it. It takes the place of the card's usual line, so a card
 * never says two things. */
export function StatusCardMessage({
	text,
	actions,
	children,
}: {
	text: ReactNode;
	actions?: ReactNode;
	/** More about it, on request. */
	children?: ReactNode;
}) {
	return (
		<div className={cn("flex flex-col items-start gap-1.5", STATUS_CARD_INSET)}>
			<p role="status" className="text-meta leading-4 text-muted-foreground">
				{text}
			</p>
			{actions && (
				<div className="flex max-w-full flex-wrap items-center gap-1.5">
					{actions}
				</div>
			)}
			{children}
		</div>
	);
}
