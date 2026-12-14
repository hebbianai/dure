import { useCallback, useMemo } from "react";
import { AttachmentChip } from "@/components/agents/chat/ChatAttachments";
import {
	ChatMessageImages,
	type ShownMessageImage,
} from "@/components/agents/chat/ChatMessageImages";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { inlineImage, showsInline } from "@/lib/team/attachmentKind";
import type { ConversationKey, TeamAttachment, TeamMessage } from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";

const NONE: readonly TeamAttachment[] = [];

interface ShownAttachment extends ShownMessageImage {
	attachment: TeamAttachment;
}

/** A message's files: PNG, JPEG, GIF and WebP as thumbnails that open in the
 * image viewer, once their bytes prove what they are; every other file as a
 * chip with its size that opens it outside the app. */
export function TeamAttachments({ conversation, message }: { conversation: ConversationKey; message: TeamMessage }) {
	const { actions } = useTeamChannels();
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
			);
			const image = inlineImage(attachment, dataB64);
			if (!image) throw new Error("team_attachment_not_an_image");
			return image;
		},
		[actions, conversation],
	);
	const files = attachments.filter((attachment) => !showsInline(attachment));
	if (attachments.length === 0) return null;
	return (
		<div className="flex flex-col gap-1.5">
			{images.length > 0 && <ChatMessageImages images={images} read={read} />}
			{files.length > 0 && (
				<div className="flex flex-wrap gap-1">
					{files.map((attachment) => (
						<AttachmentChip
							key={attachment.id}
							fileName={attachment.name}
							detail={formatBytes(attachment.bytes)}
							onOpen={() =>
								actions.openAttachment(conversation, attachment)
							}
						/>
					))}
				</div>
			)}
		</div>
	);
}
