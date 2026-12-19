import type { LucideIcon } from "lucide-react";
import type { ComponentProps, ReactNode } from "react";
import { ChatDisclosure } from "@/components/agents/chat/ChatDisclosure";
import { NoChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { messageLang } from "@/lib/i18n";

/** A line that wraps keeps its icon and chevron beside its first row: each is
 * as tall as one row, and draws itself in the middle of that. */
const alignLine = (wraps: boolean) =>
	wraps
		? "flex items-start gap-1 text-pretty [&>svg]:h-[1lh]"
		: "flex items-center gap-1";

/** A line that opens onto what is behind it, or just the line when nothing
 * is. */
export function ChatSystemLine({
	disclosureKey,
	line,
	wraps = false,
	children,
}: {
	disclosureKey: string;
	line: ReactNode;
	/** The line is a sentence that may take several rows. */
	wraps?: boolean;
	children?: ReactNode;
}) {
	const aligned = alignLine(wraps);
	if (!children) return <p className={aligned}>{line}</p>;
	return (
		<ChatDisclosure disclosureKey={disclosureKey} className="w-full">
			{(expanded) => (
				<>
					<summary
						className={`${aligned} cursor-pointer select-none hover:text-foreground/75`}
					>
						{line}
						<DisclosureChevron className="[details[open]>summary>&]:rotate-90" />
					</summary>
					{expanded && children}
				</>
			)}
		</ChatDisclosure>
	);
}

/** What neither the person nor the agent said in a conversation: one muted
 * line behind its icon (`ChatSystemLine`). */
export function ChatSystemRow({
	icon: Icon,
	line,
	disclosureKey,
	wraps,
	attention = false,
	children,
	...props
}: Omit<ComponentProps<"div">, "className"> &
	ComponentProps<typeof ChatSystemLine> & {
		icon: LucideIcon;
		/** Something the person or the agent should act on: the icon takes
		 * the attention colour. */
		attention?: boolean;
	}) {
	return (
		<div {...props} className="w-full text-[0.92em] text-muted-foreground">
			<ChatSystemLine
				disclosureKey={disclosureKey}
				wraps={wraps}
				line={
					<>
						<Icon
							aria-hidden="true"
							className={`mr-0.5 size-3.5 shrink-0${attention ? " text-status-warn" : ""}`}
						/>
						{line}
					</>
				}
			>
				{children}
			</ChatSystemLine>
		</div>
	);
}

export function ChatSystemSeparator() {
	return <span aria-hidden="true">·</span>;
}

/** What a system line opens onto: Markdown, below the command that had it
 * written, when there is one to show. */
export function ChatSystemText({
	markdown,
	command,
}: {
	markdown: string;
	command?: string;
}) {
	return (
		<div
			data-selectable
			lang={messageLang(markdown)}
			className="mt-1 border-l border-glass-hairline pl-3 text-muted-foreground"
		>
			{command && (
				<p
					lang={messageLang(command)}
					className="whitespace-pre-wrap break-words not-last:mb-2"
				>
					{command}
				</p>
			)}
			{markdown.trim() && (
				<NoChatFileLinks>
					<ChatMarkdown markdown={markdown} />
				</NoChatFileLinks>
			)}
		</div>
	);
}
