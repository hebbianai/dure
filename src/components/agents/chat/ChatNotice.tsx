import { BellDot } from "lucide-react";
import type { ReactNode } from "react";
import { ChatDisclosure } from "@/components/agents/chat/ChatDisclosure";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { messageLang, t } from "@/lib/i18n";

/** The muted line Dure's own rows in a conversation sit on: an inbox wake,
 * a notice. */
export const NOTICE_LINE = "flex items-center gap-1";

export function NoticeSeparator() {
	return <span aria-hidden="true">·</span>;
}

/** What a notice line opens onto: the markdown it stands for, muted and set
 * off by a hairline. */
export function NoticeText({ markdown }: { markdown: string }) {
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

/** A line that opens onto what is behind it, or just the line when nothing
 * is. */
export function NoticeDisclosure({
	disclosureKey,
	line,
	children,
}: {
	disclosureKey: string;
	line: ReactNode;
	children?: ReactNode;
}) {
	if (!children) return <p className={NOTICE_LINE}>{line}</p>;
	return (
		<ChatDisclosure disclosureKey={disclosureKey} className="w-full">
			{(expanded) => (
				<>
					<summary
						className={`${NOTICE_LINE} cursor-pointer select-none hover:text-foreground/75`}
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

/** Dure's notice line: its glyph and its title, such as "work-6 finished a
 * turn". A reader of the screen hears that Dure wrote it. */
export function DureNoticeLine({ title }: { title: string }) {
	return (
		<>
			<BellDot aria-hidden="true" className="mr-0.5 size-3.5 shrink-0" />
			<span className="sr-only">{t("agents.chat.notice.label")}</span>
			<span lang={messageLang(title)} className="min-w-0 truncate">
				{title}
			</span>
		</>
	);
}

/** Dure's own notice to the agent, such as a child Run's result: one muted
 * line with its title that opens onto what the agent was told, never the
 * person's message. */
export function ChatDureNotice({
	title,
	markdown,
	rowKey,
}: {
	title: string;
	markdown: string;
	rowKey: string;
}) {
	return (
		<div
			data-dure-notice
			className="w-full text-[0.92em] text-muted-foreground"
		>
			<NoticeDisclosure
				disclosureKey={`notice:${rowKey}`}
				line={<DureNoticeLine title={title} />}
			>
				{markdown.trim() ? <NoticeText markdown={markdown} /> : null}
			</NoticeDisclosure>
		</div>
	);
}
