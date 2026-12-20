import { File, ImageIcon, X } from "lucide-react";
import { useChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { IconButton } from "@/components/ui/icon-button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { isShownImageFile } from "@/lib/agents/chat/imagePresentation";
import type { PresentedMessageFile } from "@/lib/agents/chat/messageImages";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { fileHref } from "@/lib/files/fileLocation";
import { t } from "@/lib/i18n";

/** One attached file by name, marked as an image or another file, with a way
 * to take it out where it can be taken out, its size where it is known, and
 * a way to open it where it can be opened. */
export function AttachmentChip({
	fileName,
	detail,
	onOpen,
	onRemove,
}: {
	fileName: string;
	/** A short fact beside the name, such as its size. */
	detail?: string;
	onOpen?: () => void;
	onRemove?: () => void;
}) {
	const Icon = isShownImageFile(fileName) ? ImageIcon : File;
	const label = (
		<>
			<Icon aria-hidden="true" className="size-3 shrink-0" />
			<span className="max-w-32 truncate">{fileName}</span>
			{detail && (
				<span className="shrink-0 text-[0.9em] tabular-nums">{detail}</span>
			)}
		</>
	);
	return (
		<span
			data-slot="attachment-chip"
			className="flex min-w-0 items-center gap-1 rounded-md bg-glass-tint-selected px-1.5 py-0.5 text-[0.85em] text-muted-foreground"
		>
			{onOpen ? (
				<button
					type="button"
					title={fileName}
					className="flex min-w-0 items-center gap-1 rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
					onClick={onOpen}
				>
					{label}
				</button>
			) : (
				label
			)}
			{onRemove && (
				<IconButton
					title={t("agents.chat.attachmentRemove")}
					className="size-4"
					onClick={onRemove}
				>
					<X aria-hidden="true" />
				</IconButton>
			)}
		</span>
	);
}

/** The files a chat draft carries, as one row inside the composer box, each
 * by name with a way to take it out while it can be. Why the last file could
 * not be added stands above them as one quiet line, until the draft changes;
 * what is happening to them, such as an upload, moves at the end of the row.
 * Nothing while there is neither. */
export function ChatComposerAttachments<T extends Pick<DroppedFilePayload, "fileName">>({
	attachments,
	error,
	status,
	onRemove,
}: {
	attachments: readonly T[];
	error?: string;
	status?: string;
	/** Absent while the files can't be taken out, such as during their send. */
	onRemove?(index: number): void;
}) {
	if (attachments.length === 0 && !error) return null;
	return (
		<div
			data-slot="chat-composer-attachments"
			className="flex flex-col gap-1 px-1 pt-0.5"
		>
			{error && (
				<p
					role="alert"
					data-selectable
					className="m-0 text-[0.85em] text-destructive"
				>
					{error}
				</p>
			)}
			{attachments.length > 0 && (
				<div className="flex flex-wrap items-center gap-1">
					{attachments.map((file, index) => (
						<AttachmentChip
							key={`${index}:${file.fileName}`}
							fileName={file.fileName}
							onRemove={onRemove && (() => onRemove(index))}
						/>
					))}
					{status && (
						<TextShimmer
							role="status"
							className="min-w-0 break-words pl-0.5 text-[0.85em] text-muted-foreground"
						>
							{status}
						</TextShimmer>
					)}
				</div>
			)}
		</div>
	);
}

/** The files a sent message references that show by name, not as an image:
 * the same chips, quiet, under its thumbnails, each opening its file where a
 * path in the conversation opens (`ChatFileLinks`). Images it sent to a Host
 * stay there, so they are one quiet line first: how many, and where they went. */
export function ChatMessageFiles({
	files,
	imagesOnHost,
	align,
}: {
	files: readonly PresentedMessageFile[];
	imagesOnHost?: { host: string; count: number };
	align: "start" | "end";
}) {
	const openerOf = useChatFileLinks();
	return (
		<span
			data-slot="message-files"
			className={`flex max-w-full flex-wrap items-center gap-1 ${align === "end" ? "justify-end" : ""}`}
		>
			{imagesOnHost && (
				<span
					data-slot="message-images-on-host"
					className="inline-flex items-center gap-1 text-[0.85em] text-muted-foreground"
				>
					<File aria-hidden="true" className="size-3.5 shrink-0" />
					{imagesOnHost.count === 1
						? t("agents.chat.image.sentToHost", { host: imagesOnHost.host })
						: t("agents.chat.image.sentToHostCount", imagesOnHost)}
				</span>
			)}
			{files.map((file) => (
				<AttachmentChip key={file.path} fileName={file.fileName} onOpen={openerOf?.(fileHref(file.path)) ?? undefined} />
			))}
		</span>
	);
}
