import { ImageOff } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
	MessagePictures,
	useMessagePictures,
	type ViewedPicture,
} from "@/components/agents/chat/MessagePictures";
import {
	THUMBNAIL_LAYOUT,
	thumbnailBox,
} from "@/lib/agents/chat/imagePresentation";
import { t } from "@/lib/i18n";
import type { InlineImage } from "@/lib/ipc";

/** An image a message shows, wherever its bytes come from: an agent
 * transcript, a chat attachment, a team conversation's file. */
export interface ShownMessageImage {
	/** Unique within the message, and names the source exactly. */
	key: string;
	/** The pixel size, when known before the bytes arrive. */
	size?: { width: number; height: number };
	fileName?: string;
	/** The number of the `[Image #N]` token that stands for it. */
	pasteId?: number;
	/** Its file on this computer, when it is one. */
	path?: string;
}

function imageLabel({ fileName, pasteId }: ShownMessageImage) {
	if (fileName) return fileName;
	return pasteId === undefined
		? t("agents.chat.image.label")
		: t("agents.chat.image.pasted", { number: pasteId });
}

/** The picture the viewer opens for `image`, read by `read`. */
export function viewedPicture<T extends ShownMessageImage>(
	image: T,
	read: (image: T) => Promise<InlineImage>,
): ViewedPicture {
	return {
		key: image.key,
		label: imageLabel(image),
		fileName: image.fileName,
		pasteId: image.pasteId,
		path: image.path,
		read: () => read(image),
	};
}

const rem = (pixels: number) => `${pixels / 16}rem`;

/** One image of a message, in the box it keeps from before its bytes
 * arrive (`thumbnailBox`), so nothing moves when they do. Its bytes are
 * read when the box nears the viewport, by the reader its owner gives. A click
 * opens it in its conversation's viewer (`MessagePictures`), and closing the
 * viewer gives focus back to the thumbnail. One that cannot be shown tells
 * the row, which says so once for all of them. */
function MessageImageThumbnail<T extends ShownMessageImage>({
	image,
	count,
	read,
	onUnavailable,
	onSelect,
}: {
	image: T;
	read: (image: T) => Promise<InlineImage>;
	/** How many images its message holds. */
	count: number;
	onUnavailable: (key: string) => void;
	onSelect?: (image: T) => void;
}) {
	const targetRef = useRef<HTMLSpanElement>(null);
	const pictures = useMessagePictures();
	const [bytes, setBytes] = useState<InlineImage>();
	// The size a file of unknown size turns out to have.
	const [natural, setNatural] = useState<{ width: number; height: number }>();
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
				void read(image).then(
					(loaded) => {
						if (!cancelled) setBytes(loaded);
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
	const box = thumbnailBox(
		THUMBNAIL_LAYOUT.desktop,
		count,
		image.size ?? natural,
	);
	const style = { width: rem(box.width), height: rem(box.height) };
	const source = useMemo(() => bytes && `data:${bytes.mime};base64,${bytes.dataB64}`, [bytes]);
	if (source === undefined) {
		return (
			<span
				ref={targetRef}
				role="img"
				aria-label={label}
				aria-busy="true"
				style={style}
				className="block max-w-full rounded-md bg-glass-tint-hover"
			/>
		);
	}
	return (
		<button
			type="button"
			aria-label={t("agents.chat.image.open", { name: label })}
			style={style}
			onClick={(event) => {
				if (onSelect) {
					onSelect(image);
					return;
				}
				pictures?.open(key, event.currentTarget, bytes);
			}}
			className="block max-w-full cursor-zoom-in overflow-hidden rounded-md border border-glass-hairline outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
		>
			<img
				src={source}
				alt={label}
				decoding="async"
				draggable={false}
				onLoad={(event) => {
					const { naturalWidth: width, naturalHeight: height } =
						event.currentTarget;
					if (!image.size && width > 0 && height > 0) {
						setNatural({ width, height });
					}
				}}
				onError={() => onUnavailable(key)}
				className="block size-full object-cover"
			/>
		</button>
	);
}

/** The images attached to a message: a row of thumbnails that wraps, then
 * one line, the height of a line of text, for those that cannot be shown.
 * `align` is the side the row keeps to when it wraps; `read` fetches one
 * image's bytes. */
export function ChatMessageImages<T extends ShownMessageImage>({
	images,
	read,
	align = "start",
	onSelect,
}: {
	images: readonly T[];
	read: (image: T) => Promise<InlineImage>;
	align?: "start" | "end";
	/** When given, clicking a thumbnail calls this instead of opening the modal
	 * image viewer (used by Work to preview inside the conversation's right side). */
	onSelect?: (image: T) => void;
}) {
	const [unavailable, setUnavailable] = useState<ReadonlySet<string>>(
		() => new Set(),
	);
	const markUnavailable = useCallback(
		(key: string) =>
			setUnavailable((keys) => (keys.has(key) ? keys : new Set(keys).add(key))),
		[],
	);
	const shown = images.filter(({ key }) => !unavailable.has(key));
	const missing = images.length - shown.length;
	const conversation = useMessagePictures();
	const inConversation = conversation !== null && images.every(({ key }) => conversation.has(key));
	const own = useMemo(
		() => (inConversation ? [] : images.map((image) => viewedPicture(image, read))),
		[inConversation, images, read],
	);
	const row = (
		<span
			data-slot="message-images"
			className={`flex flex-col gap-1 ${align === "end" ? "items-end" : "items-start"}`}
		>
			{shown.length > 0 && (
				<span
					className={`flex max-w-full flex-wrap items-start gap-1.5 ${align === "end" ? "justify-end" : ""}`}
				>
					{shown.map((image) => (
						<MessageImageThumbnail
							key={image.key}
							image={image}
							count={images.length}
							read={read}
							onUnavailable={markUnavailable}
							onSelect={onSelect}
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
	// Outside a conversation that lists them, the message's own pictures are
	// the ones the viewer steps through.
	return inConversation ? row : <MessagePictures pictures={own}>{row}</MessagePictures>;
}
