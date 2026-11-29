import { ImageOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { ImageViewerBody } from "@/components/files/ImageViewerBody";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import type { MessageImageSourceV1 } from "@/lib/agents/chat/agentConversationTypes";
import type { PresentedMessageImage } from "@/lib/agents/chat/messageImages";
import { t } from "@/lib/i18n";
import {
	type InlineImage,
	readChatAttachment,
	readProviderTranscriptImage,
} from "@/lib/ipc";

/** How the bytes of each kind of source are read: by its owner's bounded
 * read, which refuses anything but an image of that message. */
const READ_IMAGE: {
	[Kind in MessageImageSourceV1["kind"]]: (
		source: Extract<MessageImageSourceV1, { kind: Kind }>,
	) => Promise<InlineImage>;
} = {
	provider_transcript: ({ provider, conversationId, record, index }) =>
		readProviderTranscriptImage(provider, conversationId, record, index),
	chat_attachment: ({ path }) => readChatAttachment(path),
};

function readImage(source: MessageImageSourceV1) {
	const read = READ_IMAGE[source.kind] as (
		source: MessageImageSourceV1,
	) => Promise<InlineImage>;
	return read(source);
}

function imageLabel({ fileName, pasteId }: PresentedMessageImage) {
	if (fileName) return fileName;
	return pasteId === undefined
		? t("agents.chat.image.label")
		: t("agents.chat.image.pasted", { number: pasteId });
}

/** The thumbnail's frame: the tile it reserves before its bytes arrive and
 * the one it leaves when they cannot be shown are the same size, the tallest
 * a thumbnail grows, so nothing below it moves. A thumbnail is at most twice
 * as wide as it is tall, so a wide strip stays compact and a row wraps. */
const TILE_CLASS =
	"flex size-32 items-center justify-center rounded-md border border-glass-hairline";

/** One image of a person's message. Its bytes are read when the tile nears
 * the viewport and stay with this mounted row; a click opens it in the image
 * viewer the file pane uses. */
function MessageImageThumbnail({ image }: { image: PresentedMessageImage }) {
	const targetRef = useRef<HTMLSpanElement>(null);
	// undefined while unread, null once it cannot be shown.
	const [source, setSource] = useState<string | null>();
	const [viewing, setViewing] = useState(false);
	const label = imageLabel(image);
	useEffect(() => {
		const target = targetRef.current;
		const view = target?.ownerDocument.defaultView;
		if (!target || !view) return;
		let cancelled = false;
		let requested = false;
		const observer = new view.IntersectionObserver(
			(entries) => {
				if (
					cancelled ||
					requested ||
					!entries.some(
						(entry) => entry.target === target && entry.isIntersecting,
					)
				)
					return;
				requested = true;
				observer.disconnect();
				void readImage(image.source).then(
					({ mime, dataB64 }) => {
						if (!cancelled) setSource(`data:${mime};base64,${dataB64}`);
					},
					() => {
						if (!cancelled) setSource(null);
					},
				);
			},
			{ rootMargin: "200px 0px" },
		);
		observer.observe(target);
		return () => {
			cancelled = true;
			observer.disconnect();
		};
		// The key names the source exactly, and a re-projected row hands the
		// same source over as a new object.
	}, [image.key]);
	if (source === null) {
		const unavailable = t("agents.chat.image.unavailable", { name: label });
		return (
			<span
				role="img"
				aria-label={unavailable}
				title={unavailable}
				className={`${TILE_CLASS} text-muted-foreground`}
			>
				<ImageOff aria-hidden="true" className="size-4" />
			</span>
		);
	}
	if (source === undefined) {
		return (
			<span
				ref={targetRef}
				role="img"
				aria-label={label}
				aria-busy="true"
				className={`${TILE_CLASS} bg-glass-tint-hover`}
			/>
		);
	}
	return (
		<>
			<button
				type="button"
				aria-label={t("agents.chat.image.open", { name: label })}
				onClick={() => setViewing(true)}
				className="block min-w-0 max-w-[min(100%,16rem)] cursor-zoom-in overflow-hidden rounded-md border border-glass-hairline outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
			>
				<img
					src={source}
					alt={label}
					draggable={false}
					onError={() => setSource(null)}
					className="block h-auto max-h-32 w-auto max-w-full"
				/>
			</button>
			<Dialog open={viewing} onOpenChange={setViewing}>
				<DialogContent
					aria-describedby={undefined}
					className="h-[85vh] w-[90vw] max-w-none gap-0 overflow-hidden p-0 sm:max-w-none"
				>
					<DialogTitle className="sr-only">{label}</DialogTitle>
					<ImageViewerBody src={source} name={label} />
				</DialogContent>
			</Dialog>
		</>
	);
}

/** The images a person attached to a message, as a row of thumbnails that
 * wraps. */
export function ChatMessageImages({
	images,
}: {
	images: readonly PresentedMessageImage[];
}) {
	return (
		<span
			data-slot="message-images"
			className="flex flex-wrap items-start gap-1.5"
		>
			{images.map((image) => (
				<MessageImageThumbnail key={image.key} image={image} />
			))}
		</span>
	);
}
