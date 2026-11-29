import { ImageOff } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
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

/** How a thumbnail sits: a message's only image keeps its own aspect within
 * 8rem by 16rem; several share one 8rem height, each as wide as its aspect
 * makes it within 4rem to 16rem, cropped only where that clamp cuts it, so
 * the row reads as one even strip. */
const THUMBNAIL_LAYOUT = {
	single: {
		frame: "max-w-[min(100%,16rem)]",
		image: "h-auto max-h-32 w-auto max-w-full",
	},
	row: {
		frame: "max-w-full",
		image: "h-32 w-auto min-w-16 max-w-64 object-cover",
	},
} as const;

type ThumbnailLayout = keyof typeof THUMBNAIL_LAYOUT;

/** One image of a person's message. Its bytes are read when its place nears
 * the viewport, which until then holds the tallest a thumbnail grows, so a
 * stack of unread images never admits them all at once; they stay with this
 * mounted row. A click opens the image in the viewer the file pane uses. One
 * that cannot be shown tells the row, which says so once for all of them. */
function MessageImageThumbnail({
	image,
	layout,
	onUnavailable,
}: {
	image: PresentedMessageImage;
	layout: ThumbnailLayout;
	onUnavailable: (key: string) => void;
}) {
	const targetRef = useRef<HTMLSpanElement>(null);
	const [source, setSource] = useState<string>();
	const [viewing, setViewing] = useState(false);
	const label = imageLabel(image);
	const { key } = image;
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
						if (!cancelled) onUnavailable(key);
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
	}, [key]);
	if (source === undefined) {
		return (
			<span
				ref={targetRef}
				role="img"
				aria-label={label}
				aria-busy="true"
				className="block size-32 rounded-md bg-glass-tint-hover"
			/>
		);
	}
	const classes = THUMBNAIL_LAYOUT[layout];
	return (
		<>
			<button
				type="button"
				aria-label={t("agents.chat.image.open", { name: label })}
				onClick={() => setViewing(true)}
				className={`block min-w-0 cursor-zoom-in overflow-hidden rounded-md border border-glass-hairline outline-none focus-visible:ring-3 focus-visible:ring-ring/50 ${classes.frame}`}
			>
				<img
					src={source}
					alt={label}
					draggable={false}
					onError={() => onUnavailable(key)}
					className={`block ${classes.image}`}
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

/** The images a person attached to a message: a row of thumbnails that
 * wraps, then one line, the height of a line of text, for those that cannot
 * be shown. `align` is the side the row keeps to when it wraps. */
export function ChatMessageImages({
	images,
	align = "start",
}: {
	images: readonly PresentedMessageImage[];
	align?: "start" | "end";
}) {
	const [unavailable, setUnavailable] = useState<ReadonlySet<string>>(
		() => new Set(),
	);
	const markUnavailable = useCallback(
		(key: string) =>
			setUnavailable((keys) => (keys.has(key) ? keys : new Set(keys).add(key))),
		[],
	);
	const layout: ThumbnailLayout = images.length > 1 ? "row" : "single";
	const shown = images.filter(({ key }) => !unavailable.has(key));
	const missing = images.length - shown.length;
	return (
		<span
			data-slot="message-images"
			className={`flex flex-col gap-1 ${align === "end" ? "items-end" : "items-start"}`}
		>
			{shown.length > 0 && (
				<span
					className={`flex flex-wrap items-start gap-1.5 ${align === "end" ? "justify-end" : ""}`}
				>
					{shown.map((image) => (
						<MessageImageThumbnail
							key={image.key}
							image={image}
							layout={layout}
							onUnavailable={markUnavailable}
						/>
					))}
				</span>
			)}
			{missing > 0 && (
				<span
					data-slot="message-images-unavailable"
					className="inline-flex items-center gap-1 text-[0.85em] text-muted-foreground"
				>
					<ImageOff aria-hidden="true" className="size-3.5 shrink-0" />
					{missing === 1
						? t("agents.chat.image.unavailable")
						: t("agents.chat.image.unavailableCount", { count: missing })}
				</span>
			)}
		</span>
	);
}
