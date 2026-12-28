// The one box of a failed turn: why, when it stopped, and the ways on, over
// Work's message box and in the agent's own Chat (#4550).
import type { ReactNode } from "react";
import { WaitBar } from "@/components/team/WaitBar";
import { Titled } from "@/components/ui/tooltip";
import { momentLabel } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";

const WORDS = {
	neutral: undefined,
	attention: "text-status-warn",
	danger: "text-status-error",
} as const;

export function FailedTurnBox({
	slot,
	text,
	title,
	atMs,
	atLimit = false,
	unconfirmed = false,
	inTranscript = false,
	children,
}: {
	slot: string;
	text: string;
	/** What the sentence leaves out, on hover. */
	title?: string;
	/** When it stopped. */
	atMs?: number;
	/** A limit stopped it: red stays with real failures. */
	atLimit?: boolean;
	/** Nobody knows whether the agent has the turn's message: that is no failure. */
	unconfirmed?: boolean;
	inTranscript?: boolean;
	children: ReactNode;
}) {
	const tone = unconfirmed ? "neutral" : atLimit ? "attention" : "danger";
	return (
		<WaitBar slot={slot} tone={tone} stacked inTranscript={inTranscript}>
			<div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 [&_button]:text-foreground">
				<Titled title={title}>
					<span
						role="status"
						className={cn("min-w-0 font-semibold", WORDS[tone])}
					>
						{text}
					</span>
				</Titled>
				{atMs !== undefined && (
					<span className="shrink-0 text-muted-foreground tabular-nums">{momentLabel(atMs, Date.now())}</span>
				)}
				{children}
			</div>
		</WaitBar>
	);
}
