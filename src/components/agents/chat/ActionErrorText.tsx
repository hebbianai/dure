import { Fragment } from "react";
import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import { currentLang } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { cn } from "@/lib/utils";

/** A backend code, which wraps only after ":" or "_". */
function Code({ children }: { children: string }) {
	return (
		<code>
			{children.split(/(?<=[:_])/).map((part, at) => (
				// The parts never move: their place is their identity.
				<Fragment key={at}>
					{at > 0 && <wbr />}
					{part}
				</Fragment>
			))}
		</code>
	);
}

/** An action's error as words, with a quiet details line under them: when
 * it failed, where that is known, and the raw backend token, where there is
 * one (`presentActionError`, `presentBackendRefusal`). The token stays out of
 * the sentence, and both can be selected and copied. What the system
 * said about it (`cause`) and then the details follow in muted secondary text:
 * only the sentence carries the error colour. */
export function ActionErrorText({
	presentation: { message, detail, cause, atMs },
	className,
}: {
	presentation: ActionErrorPresentation;
	className?: string;
}) {
	const at =
		atMs === undefined ? undefined : (
			<time dateTime={new Date(atMs).toISOString()}>
				{clockTimeLabel(atMs, currentLang())}
			</time>
		);
	return (
		<span data-selectable className={cn("min-w-0 flex-1", className)}>
			{message}
			{cause && (
				<span className="mt-0.5 block text-[0.85em] break-words text-muted-foreground">
					{cause}
				</span>
			)}
			{(at || detail) && (
				<span className="mt-0.5 block text-[0.85em] text-muted-foreground">
					{at}
					{at && detail && " · "}
					{detail && <Code>{detail}</Code>}
				</span>
			)}
		</span>
	);
}
