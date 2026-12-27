// Over a conversation's box: its agent waits for the person.
import { TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

const BAR = "flex w-full min-w-0 gap-2.5 rounded-lg border px-3 py-2 text-xs text-foreground";
const TONE = {
	attention: "border-status-warn/45 bg-status-warn/12",
	danger: "border-status-error/45 bg-status-error/12",
} as const;
const BUTTON =
	"group/agent-wait cursor-pointer text-left transition-colors hover:border-status-warn/65 hover:bg-status-warn/18 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-status-warn/50";

/** `action` makes the whole bar the button that does it. */
export function WaitBar({
	slot,
	tone = "attention",
	action,
	stacked = false,
	indented = false,
	children,
}: {
	slot: string;
	tone?: keyof typeof TONE | "quiet";
	action?: { readonly label: string; run(): void };
	/** Several lines: the sign stands beside the first, and the caller marks
	 * which of them is the status. */
	stacked?: boolean;
	/** A quiet line can align with the action above the box instead of the conversation text. */
	indented?: boolean;
	children: ReactNode;
}) {
	if (tone === "quiet") {
		const line = (
			<div
				data-slot={slot}
				className={cn(
					"flex shrink-0 items-start gap-1 pt-0.5 pb-1.5 text-meta text-muted-foreground",
					indented
						? "pr-1 pl-8.5 @2xl/chat:pl-7.5"
						: "mx-auto max-w-3xl pr-3 pl-2.5 @2xl/chat:pr-4 @2xl/chat:pl-4",
				)}
			>
				{children}
			</div>
		);
		// Undo ChatComposerPlace's gutters before centring the same column as the transcript.
		return indented ? line : <div className="-mx-2 @2xl/chat:-mx-3">{line}</div>;
	}
	const bar = cn(BAR, stacked ? "items-start" : "items-center");
	const body = (
		<>
			<TriangleAlert
				aria-hidden="true"
				className={cn("size-4 shrink-0", tone === "danger" ? "text-status-error" : "text-status-warn")}
			/>
			{children}
		</>
	);
	return (
		<div data-slot={slot} className="shrink-0 px-2.5 pt-1 pb-1.5 @2xl/chat:px-4">
			{action ? (
				<button
					type="button"
					data-tone={tone}
					aria-label={action.label}
					className={cn(bar, TONE.attention, BUTTON)}
					onClick={action.run}
				>
					{body}
				</button>
			) : (
				<div role={stacked ? undefined : "status"} data-tone={tone} className={cn(bar, TONE[tone])}>
					{body}
				</div>
			)}
		</div>
	);
}
