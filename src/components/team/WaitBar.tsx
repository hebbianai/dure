// Over a conversation's box: its agent waits for the person.
import { CircleAlert, Info, TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { cn } from "@/lib/utils";

const BAR = `flex w-full min-w-0 rounded-lg px-3 text-foreground ${CHAT_GLASS_SURFACE}`;
const SIGN = {
	attention: "text-status-warn",
	danger: "text-status-error",
	neutral: "text-muted-foreground",
} as const;
const ICON = {
	attention: TriangleAlert,
	danger: CircleAlert,
	neutral: Info,
} as const;
const BUTTON =
	"group/agent-wait cursor-pointer text-left transition-colors hover:border-border hover:bg-glass-menu-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 dark:hover:border-input";

/** `action` makes the whole bar the button that does it. */
export function WaitBar({
	slot,
	tone = "attention",
	action,
	stacked = false,
	indented = false,
	inTranscript = false,
	children,
}: {
	slot: string;
	tone?: keyof typeof SIGN | "quiet";
	action?: { readonly label: string; run(): void };
	/** Several lines: the sign stands beside the first, and the caller marks
	 * which of them is the status. */
	stacked?: boolean;
	/** A quiet line can align with the action above the box instead of the conversation text. */
	indented?: boolean;
	/** Among a conversation's messages, in their column and type size. */
	inTranscript?: boolean;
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
	const bar = cn(
		BAR,
		stacked ? "items-start py-2.5" : "items-center py-2",
		inTranscript ? "gap-[0.6em] text-[0.92em]" : "gap-2 text-xs",
	);
	const Icon = ICON[tone];
	const body = (
		<>
			<Icon
				data-slot="wait-bar-icon"
				aria-hidden="true"
				className={cn(
					"shrink-0",
					inTranscript ? "h-[1lh] w-[1.15em]" : stacked ? "mt-0.5 size-3.5" : "size-3.5",
					SIGN[tone],
				)}
			/>
			{children}
		</>
	);
	return (
		<div data-slot={slot} className={inTranscript ? undefined : "shrink-0 px-2.5 pt-1 pb-1.5 @2xl/chat:px-4"}>
			{action ? (
				<button
					type="button"
					data-tone={tone}
					aria-label={action.label}
					className={cn(bar, BUTTON)}
					onClick={action.run}
				>
					{body}
				</button>
			) : (
				<div role={stacked ? undefined : "status"} data-tone={tone} className={bar}>
					{body}
				</div>
			)}
		</div>
	);
}
