import {
	createContext,
	type ReactNode,
	useContext,
	useMemo,
	useState,
} from "react";
import {
	ChatMessageImages,
	type ShownMessageImage,
	viewedPicture,
} from "@/components/agents/chat/ChatMessageImages";
import { MessageFileChip } from "@/components/agents/chat/ChatAttachments";
import type { ViewedPicture } from "@/components/agents/chat/MessagePictures";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { t } from "@/lib/i18n";
import { fileKindLabel, inlineImage, showsInline } from "@/lib/team/attachmentKind";
import type {
	ConversationKey,
	TeamAttachment,
	TeamChannelsActions,
	TeamMessage,
} from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";

const NONE: readonly TeamAttachment[] = [];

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

/** Reads a picture of message `seq`, once its bytes prove it is one. */
function pictureReader(actions: TeamChannelsActions, conversation: ConversationKey, seq: number) {
	return async ({ attachment }: ShownAttachment) => {
		const { dataB64 } = await actions.readAttachment(conversation, attachment, seq);
		const image = inlineImage(attachment, dataB64);
		if (!image) throw new Error("team_attachment_not_an_image");
		return image;
	};
}

/** Every picture `messages` show, in their order, as the viewer steps
 * through them (#3114). */
export function teamPictures(
	actions: TeamChannelsActions,
	conversation: ConversationKey,
	messages: readonly TeamMessage[],
): ViewedPicture[] {
	return messages.flatMap((message) => {
		if (message.deletedAtMs !== undefined) return [];
		const read = pictureReader(actions, conversation, message.seq);
		return shownAttachments(message).map((image) => viewedPicture(image, read));
	});
}

/** A message's files: PNG, JPEG, GIF and WebP as thumbnails that open in the
 * image viewer, once their bytes prove what they are; every other file as a
 * chip with its kind and size, which the source opens, and Save and a "…"
 * menu (#3114). */
export function TeamAttachments({ conversation, message }: { conversation: ConversationKey; message: TeamMessage }) {
	const { actions } = useTeamChannels();
	const previewInSide = useContext(TeamAttachmentPreviewContext);
	const attachments = message.attachments ?? NONE;
	const images = useMemo(() => shownAttachments(message), [message]);
	const read = useMemo(
		() => pictureReader(actions, conversation, message.seq),
		[actions, conversation, message.seq],
	);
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
	const files = attachments.filter((attachment) => !showsInline(attachment));
	if (attachments.length === 0) return null;
	return (
		<div className="flex flex-col gap-1.5">
			{images.length > 0 && (
				<ChatMessageImages
					images={images}
					read={read}
					onSelect={onSelectImage}
				/>
			)}
			{files.length > 0 && (
				<div className="flex flex-wrap gap-1">
					{files.map((attachment) => (
						<MessageFileChip
							key={attachment.id}
							file={{
								fileName: attachment.name,
								detail: detailOf(attachment),
								read: () =>
									actions
										.readAttachment(conversation, attachment, message.seq)
										.then(({ dataB64 }) => dataB64),
								onOpen: () => void open(attachment),
							}}
						/>
					))}
				</div>
			)}
		</div>
	);
}
