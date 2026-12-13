import type { LucideIcon } from "lucide-react";
import type { ComponentProps, ReactNode } from "react";
import { ChatDisclosure } from "@/components/agents/chat/ChatDisclosure";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { messageLang } from "@/lib/i18n";

const LINE = "flex items-center gap-1";

/** A line that opens onto what is behind it, or just the line when nothing
 * is. */
export function ChatSystemLine({
	disclosureKey,
	line,
	children,
}: {
	disclosureKey: string;
	line: ReactNode;
	children?: ReactNode;
}) {
	if (!children) return <p className={LINE}>{line}</p>;
	return (
		<ChatDisclosure disclosureKey={disclosureKey} className="w-full">
			{(expanded) => (
				<>
					<summary
						className={`${LINE} cursor-pointer select-none hover:text-foreground/75`}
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
	children,
	...props
}: Omit<ComponentProps<"div">, "className"> &
	ComponentProps<typeof ChatSystemLine> & { icon: LucideIcon }) {
	return (
		<div {...props} className="w-full text-[0.92em] text-muted-foreground">
			<ChatSystemLine
				disclosureKey={disclosureKey}
				line={
					<>
						<Icon aria-hidden="true" className="mr-0.5 size-3.5 shrink-0" />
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

/** The Markdown a system line opens onto. */
export function ChatSystemText({ markdown }: { markdown: string }) {
	return (
		<div
			data-selectable
			lang={messageLang(markdown)}
			className="mt-1 border-l border-glass-hairline pl-3 text-muted-foreground"
		>
			<ChatMarkdown markdown={markdown} />
		</div>
	);
}
