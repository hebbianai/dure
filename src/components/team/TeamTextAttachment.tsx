import { FileText } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
	type MessageFile,
	MessageFileActions,
	MessageFileChip,
	MessageFileMenu,
} from "@/components/agents/chat/ChatAttachments";
import { useMessagePictures, type ViewedText } from "@/components/agents/chat/MessagePictures";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { buildAttachmentHtmlPreview } from "@/lib/files/htmlPreview";
import { firstLines, type ShownText } from "@/lib/files/textPreview";
import { t } from "@/lib/i18n";
import type { TextHead } from "@/lib/team/attachmentTextHeads";

const NO_MENTIONS: [] = [];

/** A text, Markdown, HTML or code file a message carries, as a card with its
 * name (#3114): Markdown as a message reads, through the same parser, which
 * renders no HTML, no taller than six lines of code; HTML as a clipped static
 * sandboxed preview; code and other text as monospace lines, cut at the card's
 * edge rather than wrapped. Where there is more, a fade and Show more open it
 * in the viewer. Until its first bytes prove it is text, and where they cannot
 * be read, it is a chip like any other file. */
export function TeamTextAttachment({
	viewed,
	head,
	file,
	onOpen,
}: {
	viewed: ViewedText;
	head: TextHead;
	file: MessageFile;
	onOpen?: () => void;
}) {
	const [text, setText] = useState<ShownText | undefined>(head.done);
	useEffect(() => {
		let live = true;
		head.promise.then(
			(read) => live && setText(read),
			() => live && setText(undefined),
		);
		return () => {
			live = false;
		};
	}, [head]);
	if (!text) return <MessageFileChip file={file} />;
	return <TextCard viewed={viewed} file={file} text={text} onOpen={onOpen} />;
}

function TextCard({
	viewed,
	file,
	text,
	onOpen,
}: {
	viewed: ViewedText;
	file: MessageFile;
	text: ShownText;
	onOpen?: () => void;
}) {
	const viewer = useMessagePictures();
	const isHtml = viewed.preview === "html";
	const htmlPreview = useMemo(
		() => (isHtml ? buildAttachmentHtmlPreview(text.text, { inline: true }) : null),
		[isHtml, text.text],
	);
	const { lines, more: cut } = useMemo(
		() => (isHtml ? { lines: "", more: false } : firstLines(text.text)),
		[isHtml, text.text],
	);
	const body = useRef<HTMLDivElement>(null);
	const [overflows, setOverflows] = useState(false);
	useLayoutEffect(() => {
		if (isHtml) return;
		const element = body.current;
		if (element) setOverflows(element.scrollHeight > element.clientHeight + 1);
	}, [isHtml, lines]);
	const more = isHtml || cut || !text.whole || overflows;
	const open = (opener: HTMLElement) => (onOpen ? onOpen() : viewer?.open(viewed.key, opener));
	return (
		<MessageFileMenu file={file}>
			<div
				data-slot="text-attachment"
				className="flex w-full max-w-xl min-w-0 flex-col overflow-hidden rounded-lg border border-border bg-card text-card-foreground"
			>
				<div className="flex min-w-0 items-center gap-1.5 border-b border-border py-1 pr-1.5 pl-2.5 text-[0.85em] text-muted-foreground">
					<button
						type="button"
						data-slot="text-attachment-name"
						onClick={(event) => open(event.currentTarget)}
						className="flex min-w-0 items-center gap-1.5 rounded-sm text-left outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring/50"
					>
						<FileText aria-hidden="true" className="size-3.5 shrink-0" />
						<span className="truncate font-medium text-foreground">{viewed.label}</span>
					</button>
					{file.detail && <span className="shrink-0 tabular-nums">{file.detail}</span>}
					<span className="ml-auto flex shrink-0 items-center gap-1">
						<MessageFileActions file={file} />
					</span>
				</div>
				{isHtml && htmlPreview ? (
					<button
						type="button"
						data-slot="html-attachment-preview"
						aria-label={t("agents.chat.image.open", { name: viewed.label })}
						onClick={(event) => open(event.currentTarget)}
						className="relative block h-48 w-full cursor-pointer overflow-hidden border-b border-border bg-white text-left outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/50"
					>
						<iframe
							title={viewed.label}
							// Opaque-origin sandbox + strict CSP in srcDoc: never executes
							// scripts or loads external network resources.
							sandbox=""
							scrolling="no"
							tabIndex={-1}
							aria-hidden="true"
							srcDoc={htmlPreview.srcdoc}
							className="pointer-events-none absolute top-0 left-0 h-[133.3334%] w-[133.3334%] origin-top-left scale-75 border-0 bg-white"
						/>
					</button>
				) : (
					/* Six monospace lines of 1.2em, and their padding. */
					<div
						ref={body}
						data-slot="text-attachment-lines"
						className="relative max-h-[calc(7.2em+1rem)] overflow-hidden px-3 py-2"
					>
						{viewed.preview === "markdown" ? (
							<TeamMessageContent body={lines} mentions={NO_MENTIONS} viewer="" className="text-[0.9em]" />
						) : (
							<pre className="m-0 overflow-hidden font-mono text-[0.8em] leading-[1.5] whitespace-pre text-foreground [tab-size:4]">
								{lines}
							</pre>
						)}
						{more && (
							<span
								aria-hidden="true"
								className="pointer-events-none absolute inset-x-0 bottom-0 h-12 bg-gradient-to-t from-card to-transparent"
							/>
						)}
					</div>
				)}
				{more && (
					<button
						type="button"
						data-slot="text-attachment-more"
						onClick={(event) => open(event.currentTarget)}
						className={`self-start px-3 pb-2 text-[0.85em] font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:underline ${isHtml ? "pt-1.5" : "pt-0.5"}`}
					>
						{t("team.attachment.showMore")}
					</button>
				)}
			</div>
		</MessageFileMenu>
	);
}
