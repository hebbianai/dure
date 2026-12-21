import { ImageOff } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { ImageViewerBody } from "@/components/files/ImageViewerBody";
import {
	Dialog,
	DialogContent,
	DialogTitle,
	DialogTrigger,
} from "@/components/ui/dialog";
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
}

function imageLabel({ fileName, pasteId }: ShownMessageImage) {
	if (fileName) return fileName;
	return pasteId === undefined
		? t("agents.chat.image.label")
		: t("agents.chat.image.pasted", { number: pasteId });
}

const rem = (pixels: number) => `${pixels / 16}rem`;

/** One image of a message, in the box it keeps from before its bytes
 * arrive (`thumbnailBox`), so nothing moves when they do. Its bytes are
 * read when the box nears the viewport, by the reader its owner gives. A click
 * opens it in the viewer the file pane uses, and closing the viewer gives
 * focus back to the thumbnail. One that cannot be shown tells the row,
 * which says so once for all of them. */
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
	const [source, setSource] = useState<string>();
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
	const box = thumbnailBox(
		THUMBNAIL_LAYOUT.desktop,
		count,
		image.size ?? natural,
	);
	const style = { width: rem(box.width), height: rem(box.height) };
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
	const thumbnailButton = (
		<button
			type="button"
			aria-label={t("agents.chat.image.open", { name: label })}
			style={style}
			onClick={onSelect ? () => onSelect(image) : undefined}
			className="block max-w-full cursor-zoom-in overflow-hidden rounded-md border border-glass-hairline outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
		>
			<img
				src={source}
				alt={label}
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
	if (onSelect) return thumbnailButton;
	return (
		<Dialog>
			<DialogTrigger asChild>{thumbnailButton}</DialogTrigger>
			{/* One row of minmax(0, 1fr): the dialog is a grid, and an implicit
			    auto row grew to the picture's own height, so a large picture ran
			    past the frame and the window (#3104). */}
			<DialogContent
				aria-describedby={undefined}
				className="h-[85vh] w-[90vw] max-w-none grid-rows-1 gap-0 overflow-hidden p-0 sm:max-w-none"
			>
				<DialogTitle className="sr-only">{label}</DialogTitle>
				<ImageViewerBody src={source} name={label} />
			</DialogContent>
		</Dialog>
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
	return (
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
}
