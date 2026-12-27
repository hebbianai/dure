import { createContext, useContext, useMemo } from "react";
import { ChatMessageFiles } from "@/components/agents/chat/ChatAttachments";
import { useMessageFilesHost } from "@/components/agents/chat/ChatAttachmentTargetContext";
import { ChatMessageImages } from "@/components/agents/chat/ChatMessageImages";
import { withoutCutNotice } from "@/lib/agents/attachmentPrompt";
import type { MessageImageV1 } from "@/lib/agents/chat/agentConversationTypes";
import { readMessageImage } from "@/lib/agents/chat/messageImageReads";
import {
	type PresentedMessageImage,
	presentUserMessage,
} from "@/lib/agents/chat/messageImages";
import {
	type DureSendHeader,
	splitDureSendHeader,
} from "@/lib/agents/dureSendHeader";
import { messageLang, t } from "@/lib/i18n";

export const CompactionCaption = createContext<string | undefined>(undefined);

/** Marks input that arrived through `dure send`, apart from what the person
 * typed. The header is in-band text, so this is a reading aid, not proof of
 * who sent it; text without a header stays unmarked either way. */
function DureSendCaption({
	header,
	className = "",
}: {
	header: DureSendHeader;
	className?: string;
}) {
	const sender = header.agentName
		? t("agents.chat.dureSend.fromAgent", { name: header.agentName })
		: t("agents.chat.dureSend.unregistered");
	return (
		<span
			data-dure-send
			title={t("agents.chat.dureSend.hint")}
			className={`mb-1 block text-[0.85em] text-muted-foreground ${className}`}
		>
			{header.label
				? t("agents.chat.dureSend.label", { sender, label: header.label })
				: sender}
		</span>
	);
}

export const readAgentMessageImage = (image: PresentedMessageImage) =>
	readMessageImage(image.source);

/** A person's message as its bubble shows it: a `dure send` header apart,
 * the rest with its images and any Work reply quote. A message Dure gave its
 * agent again inside its notice of a cut turn shows as it did at first, and
 * the messages of one notice as their words, in the order sent: the notice's
 * words are the agent's. */
export function presentBubble(
	markdown: string,
	images: readonly MessageImageV1[] | undefined,
	filesHost: string | undefined,
) {
	const written = withoutCutNotice(markdown);
	const sent = splitDureSendHeader(written);
	return {
		sent,
		message: presentUserMessage(sent ? sent.body : written, images, filesHost),
	};
}

/** How a person's message sits: in a filled bubble, an outlined one while it
 * is queued, or, when it is only pictures, bare at the bubble's edge: a fill
 * around a picture adds nothing. An earlier message is quieter until the
 * pointer is on it: its fill and words, never its pictures. A queued one is
 * not settled yet, so every message still waiting keeps the queued tone. */
const USER_BUBBLE_FRAME = {
	sent: {
		shape: "rounded-lg px-3 py-1.5 text-foreground",
		fill: "bg-glass-tint-selected",
		quietFill:
			"bg-glass-tint-selected/60 group-hover/bubble:bg-glass-tint-selected",
	},
	queued: {
		shape:
			"rounded-lg px-3 py-1.5 border border-glass-hairline text-muted-foreground",
		fill: "",
		quietFill: "",
	},
	pictures: { shape: "text-foreground", fill: "", quietFill: "" },
} as const;

const QUIET_WORDS =
	"opacity-60 transition-opacity duration-150 group-hover/bubble:opacity-100";

/** A person's message. A queued one is the same shape, quieter, and says it
 * waits for the agent to take it up; the first of a run of them says so for
 * all, and the others only to a screen reader. The images it holds show as
 * thumbnails above its text, and the other files it references as chips under
 * them (`presentUserMessage`); the typed text keeps its exact whitespace. */
export function UserBubble({
	markdown,
	images,
	dimmed = false,
	queued = false,
	followsQueued = false,
}: {
	markdown: string;
	images?: readonly MessageImageV1[];
	dimmed?: boolean;
	queued?: boolean;
	/** The message above it is queued too. */
	followsQueued?: boolean;
}) {
	const filesHost = useMessageFilesHost();
	const caption = useContext(CompactionCaption);
	const { sent, message } = useMemo(
		() => presentBubble(markdown, images, filesHost),
		[markdown, images, filesHost],
	);
	const quote = message.replyTo && (message.replyTo.words ?? t("team.message.quoteEarlier"));
	const frame = queued
		? "queued"
		: !sent &&
				!quote &&
				!message.text &&
				message.files.length === 0 &&
				message.images.length > 0
			? "pictures"
			: "sent";
	const { shape, fill, quietFill } = USER_BUBBLE_FRAME[frame];
	const quiet = dimmed && !queued;
	const words = quiet ? QUIET_WORDS : "";
	// The bubble is a flex item so that a selection stays inside it. WebKit
	// paints the space beside selected lines out to the nearest box that
	// bounds a selection: a flex item does, a block set off by its margin
	// does not, and a flex container paints none of that space (#2858).
	return (
		<div className={queued && caption ? "flex flex-col items-end" : "flex justify-end"}>
			<article
				data-selectable
				data-frame={frame}
				className={`group/bubble w-fit max-w-[85%] break-words whitespace-pre-wrap transition-colors duration-150 ${shape} ${quiet ? quietFill : fill}`}
			>
				{queued && !caption && (
					<span
						className={
							followsQueued
								? "sr-only"
								: "mb-1 block text-[0.85em] text-muted-foreground"
						}
					>
						{t("agents.chat.queuedInput")}
					</span>
				)}
				{sent && <DureSendCaption header={sent} className={words} />}
				{quote && (
					<span
						data-work-reply-quote
						lang={messageLang(quote)}
						className={`mb-1.5 block truncate border-l-2 border-foreground/25 pl-2 text-[0.85em] text-muted-foreground ${words}`}
					>
						{quote}
					</span>
				)}
				{message.images.length > 0 ||
				message.files.length > 0 ||
				message.imagesOnHost ? (
					<span className="flex flex-col gap-1.5">
						{message.images.length > 0 && (
							<ChatMessageImages
								images={message.images}
								read={readAgentMessageImage}
								align={frame === "pictures" ? "end" : "start"}
							/>
						)}
						{(message.files.length > 0 || message.imagesOnHost) && (
							<ChatMessageFiles
								files={message.files}
								imagesOnHost={message.imagesOnHost}
								align="start"
							/>
						)}
						{message.text && (
							<span lang={messageLang(message.text)} className={words}>
								{message.text}
							</span>
						)}
					</span>
				) : (
					<span lang={messageLang(message.text)} className={words}>
						{message.text}
					</span>
				)}
			</article>
			{queued && caption && (
				<span className={followsQueued ? "sr-only" : "mt-1 max-w-[85%] text-right text-[0.85em] text-muted-foreground"}>
					{caption}
				</span>
			)}
		</div>
	);
}
