import { ImageIcon, X } from "lucide-react";
import { IconButton } from "@/components/ui/icon-button";
import type { DroppedFilePayload } from "@/lib/files/externalFileDrop";
import { t } from "@/lib/i18n";

/** The files a chat draft carries, as one row inside the composer box, each
 * by name with a way to take it out. Nothing while the draft has none. */
export function ChatComposerAttachments({
	attachments,
	onRemove,
}: {
	attachments: readonly DroppedFilePayload[];
	onRemove(index: number): void;
}) {
	if (attachments.length === 0) return null;
	return (
		<div
			data-slot="chat-composer-attachments"
			className="flex flex-wrap items-center gap-1 px-1 pt-0.5"
		>
			{attachments.map((file, index) => (
				<span
					key={`${index}:${file.fileName}`}
					className="flex min-w-0 items-center gap-1 rounded-md bg-glass-tint-selected px-1.5 py-0.5 text-[0.85em] text-muted-foreground"
				>
					<ImageIcon aria-hidden="true" className="size-3 shrink-0" />
					<span className="max-w-32 truncate">{file.fileName}</span>
					<IconButton
						title={t("agents.chat.attachmentRemove")}
						className="size-4"
						onClick={() => onRemove(index)}
					>
						<X aria-hidden="true" />
					</IconButton>
				</span>
			))}
		</div>
	);
}
