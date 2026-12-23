import { Download, Ellipsis, File, ImageIcon, X } from "lucide-react";
import type { ReactNode } from "react";
import { useMessageFilesHost } from "@/components/agents/chat/ChatAttachmentTargetContext";
import { useChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { IconButton } from "@/components/ui/icon-button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { isShownImageFile } from "@/lib/agents/chat/imagePresentation";
import {
	readLocalFileBytes,
	revealMessageFile,
	saveMessageFile,
	shareMessageFile,
} from "@/lib/agents/chat/messageFileActions";
import type { PresentedMessageFile } from "@/lib/agents/chat/messageImages";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { revealLabel } from "@/lib/files/revealLabel";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** One attached file by name, marked as an image or another file, with a way
 * to take it out where it can be taken out, its size where it is known, and
 * a way to open it where it can be opened. */
function AttachmentChip({
	fileName,
	detail,
	onOpen,
	onRemove,
	actions,
}: {
	fileName: string;
	/** A short fact beside the name, such as its size. */
	detail?: string;
	onOpen?: () => void;
	onRemove?: () => void;
	/** What can be done with the file, after its name. */
	actions?: ReactNode;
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
			{actions}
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

/** One attached picture, small, in place of its name, which it is still
 * called by, with a way to take it out where it can be taken out. */
function AttachmentPicture({
	fileName,
	src,
	onRemove,
}: {
	fileName: string;
	src: string;
	onRemove?: () => void;
}) {
	return (
		<span
			data-slot="attachment-picture"
			className="relative flex h-14 max-w-40 shrink-0"
		>
			<img
				src={src}
				alt={fileName}
				title={fileName}
				draggable={false}
				className="block h-full w-auto max-w-full rounded-md border border-glass-hairline bg-glass-tint-hover object-cover"
			/>
			{onRemove && (
				<IconButton
					title={t("agents.chat.attachmentRemove")}
					className="absolute top-0.5 right-0.5 size-4 rounded-full border border-border bg-secondary text-foreground shadow-sm hover:bg-accent"
					onClick={onRemove}
				>
					<X aria-hidden="true" />
				</IconButton>
			)}
		</span>
	);
}

/** A file a message carries, to save, show where it sits and share. */
export interface MessageFile {
	fileName: string;
	/** A short fact beside the name, such as its kind and size. */
	detail?: string;
	/** Its file on this computer, when it is one. */
	path?: string;
	/** All of its bytes, base64. */
	read(): Promise<string>;
	onOpen?: () => void;
}

interface MessageFileItem {
	key: string;
	label: string;
	run(): void;
}

/** What can be done with a message's file, Save first: show it where it
 * sits (Finder, Explorer or its folder) for a file that is one here, Share…
 * where the platform has a share sheet. */
function messageFileItems(file: MessageFile): MessageFileItem[] {
	const { path } = file;
	const save = () => {
		file
			.read()
			.then((dataB64) => saveMessageFile(file.fileName, dataB64))
			.catch(() => showErrorToast(t("files.message.saveFailed")));
	};
	return [
		{ key: "save", label: t("common.save"), run: save },
		...(path ? [{ key: "reveal", label: revealLabel(), run: () => void revealMessageFile(path) }] : []),
		...(isMacPlatform()
			? [{ key: "share", label: t("common.share"), run: () => void shareMessageFile(file, file.read) }]
			: []),
	];
}

/** Save and a "…" menu with the rest, beside a message's file (#3114). */
export function MessageFileActions({ file }: { file: MessageFile }) {
	const [save, ...more] = messageFileItems(file);
	return (
		<>
			<IconButton title={save.label} className="size-4" onClick={save.run}>
				<Download aria-hidden="true" />
			</IconButton>
			{more.length > 0 && (
				<DropdownMenu>
					<DropdownMenuTrigger asChild>
						<IconButton title={t("files.message.more")} className="size-4">
							<Ellipsis aria-hidden="true" />
						</IconButton>
					</DropdownMenuTrigger>
					<DropdownMenuContent align="end">
						{more.map((item) => (
							<DropdownMenuItem key={item.key} onSelect={item.run}>
								{item.label}
							</DropdownMenuItem>
						))}
					</DropdownMenuContent>
				</DropdownMenu>
			)}
		</>
	);
}

/** A right-click on a message's file opens its own menu, in place of the
 * message's. */
export function MessageFileMenu({ file, children }: { file: MessageFile; children: ReactNode }) {
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
			<ContextMenuContent>
				{messageFileItems(file).map((item) => (
					<ContextMenuItem key={item.key} onSelect={item.run}>
						{item.label}
					</ContextMenuItem>
				))}
			</ContextMenuContent>
		</ContextMenu>
	);
}

/** A message's file as a chip with Save and a "…" menu (#3114), and the same
 * menu on a right-click. */
export function MessageFileChip({ file }: { file: MessageFile }) {
	return (
		<MessageFileMenu file={file}>
			<span data-slot="message-file" className="inline-flex min-w-0">
				<AttachmentChip
					fileName={file.fileName}
					detail={file.detail}
					onOpen={file.onOpen}
					actions={<MessageFileActions file={file} />}
				/>
			</span>
		</MessageFileMenu>
	);
}

/** The files a chat draft carries, as one row inside the composer box, each
 * by name with a way to take it out while it can be, or as its own small
 * picture where the caller has one. Why the last file could not be added
 * stands above them as one quiet line, until the draft changes; what is
 * happening to them, such as an upload, moves at the end of the row. Nothing
 * while there is neither. */
export function ChatComposerAttachments<T extends Pick<DroppedFilePayload, "fileName">>({
	attachments,
	error,
	status,
	onRemove,
	pictureOf,
}: {
	attachments: readonly T[];
	error?: string;
	status?: string;
	/** Absent while the files can't be taken out, such as during their send. */
	onRemove?(index: number): void;
	/** A small picture of the file, as an image's address, where there is one. */
	pictureOf?(file: T): string | undefined;
}) {
	if (attachments.length === 0 && !error) return null;
	const pictures = attachments.map((file) => pictureOf?.(file));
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
				// Names beside pictures stand on the pictures' foot.
				<div
					className={`flex flex-wrap gap-1 ${pictures.some(Boolean) ? "items-end" : "items-center"}`}
				>
					{attachments.map((file, index) => {
						const key = `${index}:${file.fileName}`;
						const picture = pictures[index];
						const remove = onRemove && (() => onRemove(index));
						return picture ? (
							<AttachmentPicture
								key={key}
								fileName={file.fileName}
								src={picture}
								onRemove={remove}
							/>
						) : (
							<AttachmentChip
								key={key}
								fileName={file.fileName}
								onRemove={remove}
							/>
						);
					})}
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
	// Files on another computer can't be read here, so they keep only their name.
	const local = useMessageFilesHost() === undefined;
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
			{files.map((file) => {
				const onOpen = openerOf?.({ path: file.path }) ?? undefined;
				return local ? (
					<MessageFileChip
						key={file.path}
						file={{ fileName: file.fileName, path: file.path, read: () => readLocalFileBytes(file.path), onOpen }}
					/>
				) : (
					<AttachmentChip key={file.path} fileName={file.fileName} onOpen={onOpen} />
				);
			})}
		</span>
	);
}
