import {
	createContext,
	type ReactNode,
	useCallback,
	useContext,
	useMemo,
	useState,
} from "react";
import { AttachmentChip } from "@/components/agents/chat/ChatAttachments";
import {
	ChatMessageImages,
	type ShownMessageImage,
} from "@/components/agents/chat/ChatMessageImages";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { t } from "@/lib/i18n";
import { fileKindLabel, inlineImage, showsInline } from "@/lib/team/attachmentKind";
import type { ConversationKey, TeamAttachment, TeamMessage } from "@/lib/team/teamModel";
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

/** A message's files: PNG, JPEG, GIF and WebP as thumbnails that open in the
 * image viewer, once their bytes prove what they are; every other file as a
 * chip with its kind and size, which the source opens. */
export function TeamAttachments({ conversation, message }: { conversation: ConversationKey; message: TeamMessage }) {
	const { actions } = useTeamChannels();
	const previewInSide = useContext(TeamAttachmentPreviewContext);
	const attachments = message.attachments ?? NONE;
	const images = useMemo<ShownAttachment[]>(
		() =>
			attachments
				.filter(showsInline)
				.map((attachment) => ({
					key: attachment.id,
					fileName: attachment.name,
					attachment,
				})),
		[attachments],
	);
	const read = useCallback(
		async ({ attachment }: ShownAttachment) => {
			const { dataB64 } = await actions.readAttachment(
				conversation,
				attachment,
				message.seq,
			);
			const image = inlineImage(attachment, dataB64);
			if (!image) throw new Error("team_attachment_not_an_image");
			return image;
		},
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
	const files = attachments.filter((attachment) => !showsInline(attachment));
	if (attachments.length === 0) return null;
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
						<AttachmentChip
							key={attachment.id}
							fileName={attachment.name}
							detail={detailOf(attachment)}
							onOpen={() => void open(attachment)}
						/>
					))}
				</div>
			)}
		</div>
	);
}
