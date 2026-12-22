import {
	createContext,
	type ReactNode,
	useContext,
	useMemo,
	useState,
} from "react";
import { type MessageFile, MessageFileChip } from "@/components/agents/chat/ChatAttachments";
import {
	ChatMessageImages,
	type ShownMessageImage,
	viewedPicture,
} from "@/components/agents/chat/ChatMessageImages";
import {
	MessagePictures,
	useMessagePictures,
	type ViewedFile,
	type ViewedText,
} from "@/components/agents/chat/MessagePictures";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { TeamTextAttachment } from "@/components/team/TeamTextAttachment";
import { t } from "@/lib/i18n";
import { fileKindLabel, inlineImage, showsInline, textPreviewOf } from "@/lib/team/attachmentKind";
import { textHead } from "@/lib/team/attachmentTextHeads";
import type {
	ConversationKey,
	TeamAttachment,
	TeamChannelsActions,
	TeamMessage,
	TeamPrincipal,
} from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";

const NONE: readonly TeamAttachment[] = [];
const NO_MENTIONS: readonly TeamPrincipal[] = [];

type TeamAttachmentPreviewHandler = (target: {
	readonly conversation: ConversationKey;
	readonly attachment: TeamAttachment;
	readonly seq: number;
}) => void;

const TeamAttachmentPreviewContext =
	createContext<TeamAttachmentPreviewHandler | null>(null);

/** Lets a conversation surface (such as Work) open clicked message attachments
 * in its own side preview rather than launching the OS viewer or a modal. */
export function TeamAttachmentPreviewProvider({
	onPreview,
	children,
}: {
	onPreview: TeamAttachmentPreviewHandler | null;
	children: ReactNode;
}) {
	return (
		<TeamAttachmentPreviewContext.Provider value={onPreview}>
			{children}
		</TeamAttachmentPreviewContext.Provider>
	);
}

interface ShownAttachment extends ShownMessageImage {
	attachment: TeamAttachment;
}

/** The files of `message` that show as pictures. */
function shownAttachments(message: TeamMessage): ShownAttachment[] {
	return (message.attachments ?? NONE).filter(showsInline).map((attachment) => ({
		key: attachment.id,
		fileName: attachment.name,
		attachment,
	}));
}

/** The files of `message` that show their first lines. */
function textAttachments(message: TeamMessage): TeamAttachment[] {
	return (message.attachments ?? NONE).filter((attachment) => !showsInline(attachment) && textPreviewOf(attachment));
}

/** Reads a picture of message `seq`, once its bytes prove it is one. */
function pictureReader(actions: TeamChannelsActions, conversation: ConversationKey, seq: number) {
	return async ({ attachment }: ShownAttachment) => {
		const { dataB64 } = await actions.readAttachment(conversation, attachment, seq);
		const image = inlineImage(attachment, dataB64);
		if (!image) throw new Error("team_attachment_not_an_image");
		return image;
	};
}

/** A text file of message `seq`, as the viewer opens it. */
export function viewedText(
	actions: TeamChannelsActions,
	conversation: ConversationKey,
	seq: number,
	attachment: TeamAttachment,
): ViewedText {
	return {
		kind: "text",
		key: attachment.id,
		label: attachment.name,
		preview: textPreviewOf(attachment) ?? "text",
		byteSize: attachment.bytes,
		read: () =>
			textHead(actions, conversation, seq, attachment).promise.then((text) => {
				if (!text) throw new Error("team_attachment_not_text");
				return text;
			}),
		bytes: () => actions.readAttachment(conversation, attachment, seq).then(({ dataB64 }) => dataB64),
		markdown: (text) => <TeamMessageContent body={text} mentions={NO_MENTIONS} viewer="" />,
	};
}

/** The files of `message` the viewer steps through, as they show: its
 * pictures, then its text files. */
function viewedFiles(actions: TeamChannelsActions, conversation: ConversationKey, message: TeamMessage): ViewedFile[] {
	if (message.deletedAtMs !== undefined) return [];
	const read = pictureReader(actions, conversation, message.seq);
	return [
		...shownAttachments(message).map((image) => viewedPicture(image, read)),
		...textAttachments(message).map((attachment) => viewedText(actions, conversation, message.seq, attachment)),
	];
}

/** Every picture and text file `messages` show, in their order, as the
 * viewer steps through them (#3114). */
export function teamPictures(
	actions: TeamChannelsActions,
	conversation: ConversationKey,
	messages: readonly TeamMessage[],
): ViewedFile[] {
	return messages.flatMap((message) => viewedFiles(actions, conversation, message));
}

/** A message's files: PNG, JPEG, GIF and WebP as thumbnails, and text,
 * Markdown and code as a card with their first lines, that open in the
 * viewer, once their bytes prove what they are; every other file as a chip
 * with its kind and size, which the source opens. Each has Save and a "…"
 * menu (#3114). */
export function TeamAttachments({ conversation, message }: { conversation: ConversationKey; message: TeamMessage }) {
	const { actions } = useTeamChannels();
	const previewInSide = useContext(TeamAttachmentPreviewContext);
	const attachments = message.attachments ?? NONE;
	const images = useMemo(() => shownAttachments(message), [message]);
	const texts = useMemo(() => textAttachments(message), [message]);
	const read = useMemo(
		() => pictureReader(actions, conversation, message.seq),
		[actions, conversation, message.seq],
	);
	const viewer = useMessagePictures();
	const own = useMemo(() => viewedFiles(actions, conversation, message), [actions, conversation, message]);
	const inConversation = own.length === 0 || (viewer !== null && own.every(({ key }) => viewer.has(key)));
	const [opening, setOpening] = useState<ReadonlySet<string>>(new Set());
	const [failed, setFailed] = useState<ReadonlySet<string>>(new Set());
	const mark = (set: typeof setOpening, id: string, on: boolean) =>
		set((now) => {
			const next = new Set(now);
			if (on) next.add(id);
			else next.delete(id);
			return next;
		});
	const open = async (attachment: TeamAttachment) => {
		if (previewInSide) {
			previewInSide({ conversation, attachment, seq: message.seq });
			return;
		}
		if (opening.has(attachment.id)) return;
		mark(setOpening, attachment.id, true);
		mark(setFailed, attachment.id, false);
		try {
			await actions.openAttachment(conversation, attachment, message.seq);
		} catch {
			mark(setFailed, attachment.id, true);
		} finally {
			mark(setOpening, attachment.id, false);
		}
	};
	const detailOf = (attachment: TeamAttachment) => {
		if (opening.has(attachment.id)) return t("team.attachment.opening");
		if (failed.has(attachment.id)) return t("team.attachment.notOpened");
		const kind = fileKindLabel(attachment.name);
		const size = formatBytes(attachment.bytes);
		return kind ? `${kind} · ${size}` : size;
	};
	const onSelectImage = useMemo(
		() =>
			previewInSide
				? (shown: ShownAttachment) =>
						previewInSide({
							conversation,
							attachment: shown.attachment,
							seq: message.seq,
						})
				: undefined,
		[previewInSide, conversation, message.seq],
	);
	const fileOf = (attachment: TeamAttachment): MessageFile => ({
		fileName: attachment.name,
		detail: detailOf(attachment),
		read: () => actions.readAttachment(conversation, attachment, message.seq).then(({ dataB64 }) => dataB64),
		onOpen: () => void open(attachment),
	});
	const files = attachments.filter((attachment) => !showsInline(attachment) && !texts.includes(attachment));
	if (attachments.length === 0) return null;
	const shown = (
		<div className="flex flex-col gap-1.5">
			{images.length > 0 && (
				<ChatMessageImages
					images={images}
					read={read}
					onSelect={onSelectImage}
				/>
			)}
			{texts.map((attachment) => (
				<TeamTextAttachment
					key={attachment.id}
					viewed={viewedText(actions, conversation, message.seq, attachment)}
					head={textHead(actions, conversation, message.seq, attachment)}
					file={fileOf(attachment)}
					onOpen={
						previewInSide
							? () => previewInSide({ conversation, attachment, seq: message.seq })
							: undefined
					}
				/>
			))}
			{files.length > 0 && (
				<div className="flex flex-wrap gap-1">
					{files.map((attachment) => (
						<MessageFileChip key={attachment.id} file={fileOf(attachment)} />
					))}
				</div>
			)}
		</div>
	);
	// Outside a conversation that lists them, the message's own files are the
	// ones the viewer steps through. When a surface previews files in its own
	// side pane (Work), no fallback modal viewer mounts here.
	return inConversation || previewInSide ? shown : <MessagePictures pictures={own}>{shown}</MessagePictures>;
}
