import { ChevronLeft, ChevronRight, Download, Ellipsis, ImageOff } from "lucide-react";
import {
	createContext,
	type KeyboardEvent,
	type ReactNode,
	Suspense,
	use,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import { LazyCodeEditor } from "@/components/editor/LazyCodeEditor";
import { ImageViewerBody } from "@/components/files/ImageViewerBody";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { IconButton } from "@/components/ui/icon-button";
import {
	copyPicture,
	type PictureOrigin,
	revealMessageFile,
	saveMessageFile,
	savePicture,
	shareMessageFile,
	sharePicture,
} from "@/lib/agents/chat/messageFileActions";
import { pictureViewerKey } from "@/lib/agents/chat/pictureViewer";
import { buildAttachmentHtmlPreview } from "@/lib/files/htmlPreview";
import { revealLabel } from "@/lib/files/revealLabel";
import {
	decodeTextHead,
	HTML_VIEWER_MAX_BYTES,
	type ShownText,
	TEXT_PREVIEW_BYTES,
	type TextPreview,
} from "@/lib/files/textPreview";
import { t } from "@/lib/i18n";
import type { InlineImage } from "@/lib/ipc";
import { base64ToBytes } from "@/lib/platform/base64";
import { showCopyFailure } from "@/lib/platform/clipboardWrite";
import { showErrorToast, showToast } from "@/lib/toast";
import { formatBytes } from "@/lib/usage/systemResources";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** One picture of a conversation, as the viewer opens it. */
export interface ViewedPicture extends PictureOrigin {
	kind?: "picture";
	/** Names it in its conversation: the key its thumbnail has. */
	key: string;
	label: string;
	read(): Promise<InlineImage>;
}

/** One text file of a conversation, as the viewer opens it. */
export interface ViewedText {
	kind: "text";
	/** Names it in its conversation: the key its card has. */
	key: string;
	label: string;
	preview: TextPreview;
	/** Total byte size when known, used to cap full-document HTML viewer loads. */
	byteSize?: number;
	/** Its file on this computer, when it is one. */
	path?: string;
	read(): Promise<ShownText>;
	/** All of its bytes, base64, to save or share. */
	bytes(): Promise<string>;
	/** Markdown as its conversation renders a message's: no HTML. */
	markdown(text: string): ReactNode;
}

/** What the viewer steps through: a conversation's pictures and text
 * files, in the order they show. */
export type ViewedFile = ViewedPicture | ViewedText;

interface PictureScope {
	has(key: string): boolean;
	/** Opens the viewer on `key`; `image`, the bytes its thumbnail already
	 * holds, spares a second read. Closing gives focus back to `opener`. */
	open(key: string, opener: HTMLElement | null, image?: InlineImage): void;
}

const MessagePicturesContext = createContext<PictureScope | null>(null);

/** The conversation whose pictures a thumbnail steps through, if one is
 * around it. */
export function useMessagePictures(): PictureScope | null {
	return use(MessagePicturesContext);
}

interface Opened {
	key: string;
	opener: HTMLElement | null;
	open: boolean;
}

/** A conversation's pictures and text files in its order, and the one
 * viewer they open in (#3114): a thumbnail or a card opens it on its file,
 * and Left and Right step through the rest of the conversation's, across its
 * messages. The list comes from the conversation's data, not from what is on
 * screen, so the count holds where the timeline renders only the rows near
 * the view. */
export function MessagePictures({
	pictures,
	children,
}: {
	pictures: readonly ViewedFile[];
	children: ReactNode;
}) {
	const [opened, setOpened] = useState<Opened | null>(null);
	const reads = useRef(new Map<string, Promise<InlineImage>>());
	const scope = useMemo<PictureScope>(() => {
		const keys = new Set(pictures.map(({ key }) => key));
		return {
			has: (key) => keys.has(key),
			open: (key, opener, image) => {
				if (image && !reads.current.has(key)) reads.current.set(key, Promise.resolve(image));
				setOpened({ key, opener, open: true });
			},
		};
	}, [pictures]);
	const imageOf = useCallback((picture: ViewedPicture) => {
		const held = reads.current.get(picture.key);
		if (held) return held;
		const image = picture.read();
		reads.current.set(picture.key, image);
		// A read that failed is tried again the next time.
		image.catch(() => {
			if (reads.current.get(picture.key) === image) reads.current.delete(picture.key);
		});
		return image;
	}, []);
	const at = opened ? pictures.findIndex(({ key }) => key === opened.key) : -1;
	return (
		<MessagePicturesContext value={scope}>
			{children}
			{opened && at >= 0 && (
				<FileViewer
					files={pictures}
					at={at}
					open={opened.open}
					imageOf={imageOf}
					onStep={(index) => setOpened((now) => now && { ...now, key: pictures[index].key })}
					onClose={() => setOpened((now) => now && { ...now, open: false })}
					onClosed={() => {
						if (opened.opener?.isConnected) opened.opener.focus();
						setOpened(null);
					}}
				/>
			)}
		</MessagePicturesContext>
	);
}

/** The whole margin beside the picture steps; the round button in it says
 * so. */
function StepButton({ side, onClick }: { side: "previous" | "next"; onClick(): void }) {
	const previous = side === "previous";
	const Icon = previous ? ChevronLeft : ChevronRight;
	return (
		<button
			type="button"
			data-slot={`picture-${side}`}
			aria-label={t(previous ? "agents.chat.image.previous" : "agents.chat.image.next")}
			onClick={onClick}
			className={`group/step absolute inset-y-12 flex w-14 items-center justify-center outline-none ${previous ? "left-0" : "right-0"}`}
		>
			<span className="flex size-9 items-center justify-center rounded-full border border-border bg-secondary text-foreground shadow-sm transition-colors group-hover/step:bg-accent group-focus-visible/step:ring-3 group-focus-visible/step:ring-ring/50">
				<Icon className="size-5" />
			</span>
		</button>
	);
}

/** A text file in the viewer: Markdown as its conversation renders a message,
 * HTML as a static sandboxed preview (reading full bytes up to the viewer cap
 * when the 64 KB head is truncated), code in the read-only editor, and other
 * text as monospace lines. */
export function TextViewerBody({
	file,
	text,
	className = "px-14 pt-12 pb-4",
	wrap = true,
	flush = false,
}: {
	file: Pick<ViewedText, "label" | "preview" | "markdown"> &
		Partial<Pick<ViewedText, "bytes" | "byteSize">>;
	text: ShownText;
	className?: string;
	/** Whether code and plain-text lines wrap (`false` scrolls horizontally). */
	wrap?: boolean;
	/** Render edge-to-edge without an inner border (e.g., side preview pane). */
	flush?: boolean;
}) {
	const [fullHtml, setFullHtml] = useState<{ source: ShownText; value: ShownText }>();
	const readBytes = useRef(file.bytes);
	readBytes.current = file.bytes;
	const canReadFullHtml =
		file.preview === "html" &&
		!text.whole &&
		Boolean(file.bytes) &&
		(file.byteSize === undefined || file.byteSize <= HTML_VIEWER_MAX_BYTES);

	useEffect(() => {
		if (!canReadFullHtml) return;
		const read = readBytes.current;
		if (!read) return;
		let live = true;
		void read()
			.then((dataB64) => {
				if (!live) return;
				if (dataB64.length > Math.ceil((HTML_VIEWER_MAX_BYTES * 4) / 3) + 4) return;
				const bytes = base64ToBytes(dataB64);
				if (bytes.length > HTML_VIEWER_MAX_BYTES) return;
				const decoded = decodeTextHead(bytes);
				if (decoded !== undefined) {
					setFullHtml({ source: text, value: { text: decoded, whole: true } });
				}
			})
			.catch(() => {
				// Fall back to the 64 KB head already displayed.
			});
		return () => {
			live = false;
		};
	}, [canReadFullHtml, text]);

	const shown = fullHtml?.source === text ? fullHtml.value : text;
	const htmlPreview = useMemo(
		() => (file.preview === "html" ? buildAttachmentHtmlPreview(shown.text) : null),
		[file.preview, shown.text],
	);
	const plain = (
		<pre
			className={
				wrap
					? "m-0 font-mono text-[0.8125rem] leading-5 break-words whitespace-pre-wrap text-foreground"
					: "m-0 font-mono text-[0.8125rem] leading-5 whitespace-pre text-foreground [tab-size:4]"
			}
		>
			{shown.text}
		</pre>
	);
	return (
		<div data-slot="text-viewer" className={`flex h-full min-h-0 flex-col ${className}`}>
			{file.preview === "html" && htmlPreview ? (
				<div
					data-slot="html-viewer"
					className={
						flush
							? "flex min-h-0 flex-1 flex-col overflow-hidden"
							: "flex min-h-0 flex-1 flex-col overflow-hidden rounded-md border border-border"
					}
				>
					{htmlPreview.hasScripts && (
						<div
							data-slot="html-viewer-scripts-notice"
							className="flex shrink-0 items-center gap-2 border-b border-border/60 px-3 py-1 text-[11px] text-muted-foreground"
						>
							<span className="min-w-0 flex-1">
								{t("panels.fileViewer.htmlScriptsBlocked")}
							</span>
						</div>
					)}
					<iframe
						title={file.label}
						// Opaque-origin sandbox: blocks scripts, forms, popups,
						// top-level navigation and parent origin access; strict CSP in
						// srcDoc also blocks external subresource fetches.
						sandbox=""
						className="min-h-0 w-full flex-1 border-0 bg-white"
						srcDoc={htmlPreview.srcdoc}
					/>
				</div>
			) : file.preview === "code" ? (
				<div className="min-h-0 flex-1 overflow-hidden rounded-md border border-border">
					<Suspense fallback={<div className="h-full overflow-auto p-3">{plain}</div>}>
						<LazyCodeEditor
							value={shown.text}
							fileName={file.label}
							readOnly
							wordWrap={wrap}
						/>
					</Suspense>
				</div>
			) : (
				<div className="min-h-0 flex-1 overflow-auto">
					<div className={file.preview === "markdown" || wrap ? "mx-auto max-w-3xl pb-6" : "min-w-max pb-6"}>
						{file.preview === "markdown" ? file.markdown(shown.text) : plain}
					</div>
				</div>
			)}
			{!shown.whole && (
				<p
					data-slot="text-viewer-cut"
					className={
						flush
							? "m-0 shrink-0 border-t border-border/60 px-3 py-1.5 text-center text-xs text-muted-foreground"
							: "m-0 shrink-0 pt-2 text-center text-xs text-muted-foreground"
					}
				>
					{t("files.message.cut", { size: formatBytes(TEXT_PREVIEW_BYTES) })}
				</p>
			)}
		</div>
	);
}

interface Shown {
	key: string;
	image?: InlineImage;
	text?: ShownText;
}

function FileViewer({
	files,
	at,
	open,
	imageOf,
	onStep,
	onClose,
	onClosed,
}: {
	files: readonly ViewedFile[];
	at: number;
	open: boolean;
	imageOf(picture: ViewedPicture): Promise<InlineImage>;
	onStep(index: number): void;
	onClose(): void;
	onClosed(): void;
}) {
	const file = files[at];
	const count = files.length;
	const [shown, setShown] = useState<Shown>();
	useEffect(() => {
		let live = true;
		const show = (content: Omit<Shown, "key">) => live && setShown({ key: file.key, ...content });
		if (file.kind === "text") file.read().then((text) => show({ text }), () => show({}));
		else imageOf(file).then((image) => show({ image }), () => show({}));
		return () => {
			live = false;
		};
	}, [file, imageOf]);
	const now = shown?.key === file.key ? shown : undefined;
	const image = now?.image;
	const text = now?.text;
	const failed = now !== undefined && !image && !text;
	const source = useMemo(() => image && `data:${image.mime};base64,${image.dataB64}`, [image]);
	const mac = isMacPlatform();
	const step = (by: -1 | 1) => {
		const next = at + by;
		if (next >= 0 && next < count) onStep(next);
	};
	const save = () => {
		if (file.kind === "text") {
			file
				.bytes()
				.then((dataB64) => saveMessageFile(file.label, dataB64))
				.catch(() => showErrorToast(t("files.message.saveFailed")));
			return;
		}
		imageOf(file)
			.then((bytes) => savePicture(file, bytes))
			.catch(() => showErrorToast(t("agents.chat.image.saveFailed")));
	};
	const copy = () => {
		if (file.kind === "text") return;
		copyPicture(imageOf(file)).then(
			() => showToast(t("common.copiedToClipboard")),
			() => showCopyFailure(),
		);
	};
	const share = () => {
		if (file.kind === "text") void shareMessageFile({ path: file.path, fileName: file.label }, file.bytes);
		else void imageOf(file).then((bytes) => sharePicture(file, bytes));
	};
	const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
		// The "…" menu's own keys stay its own.
		if (event.defaultPrevented || (event.target as Element).closest?.('[role="menu"]')) return;
		const action = pictureViewerKey(event, {
			mac,
			textSelected: Boolean(event.currentTarget.ownerDocument.getSelection()?.toString()),
		});
		if (!action) return;
		event.preventDefault();
		if (action === "previous") step(-1);
		else if (action === "next") step(1);
		else if (!image && !text) return;
		else if (action === "save") save();
		else copy();
	};
	return (
		<Dialog
			open={open}
			onOpenChange={(next) => {
				if (!next) onClose();
			}}
		>
			<DialogContent
				aria-describedby={undefined}
				onKeyDown={onKeyDown}
				onCloseAutoFocus={(event) => {
					event.preventDefault();
					onClosed();
				}}
				className="h-[85vh] w-[90vw] max-w-none grid-rows-1 gap-0 overflow-hidden p-0 sm:max-w-none"
			>
				<DialogTitle className={file.kind === "text" ? "absolute top-3 left-4 max-w-[50%] truncate text-sm font-medium" : "sr-only"}>
					{file.label}
				</DialogTitle>
				{source ? (
					<ImageViewerBody key={file.key} src={source} name={file.label} />
				) : file.kind === "text" && text ? (
					<TextViewerBody key={file.key} file={file} text={text} />
				) : failed ? (
					<p className="m-0 flex h-full items-center justify-center gap-1.5 text-muted-foreground">
						<ImageOff aria-hidden="true" className="size-4" />
						{t("agents.chat.image.unavailable")}
					</p>
				) : (
					<div aria-busy="true" className="h-full" />
				)}
				{count > 1 && (
					<span
						data-slot="picture-position"
						className={`absolute text-xs text-muted-foreground tabular-nums ${file.kind === "text" ? "top-3.5 left-1/2 -translate-x-1/2" : "top-3 left-4"}`}
					>
						{t("agents.chat.image.position", { index: at + 1, count })}
					</span>
				)}
				<div className="absolute top-2.5 right-10 flex items-center gap-0.5">
					<IconButton title={t("common.save")} disabled={!image && !text} onClick={save}>
						<Download />
					</IconButton>
					{(file.kind !== "text" || file.path || mac) && (
						<DropdownMenu>
							<DropdownMenuTrigger asChild>
								<IconButton title={t("agents.chat.image.more")} disabled={!image && !text}>
									<Ellipsis />
								</IconButton>
							</DropdownMenuTrigger>
							<DropdownMenuContent align="end">
								{file.kind !== "text" && (
									<DropdownMenuItem onSelect={copy}>{t("agents.chat.image.copy")}</DropdownMenuItem>
								)}
								{file.path && (
									<DropdownMenuItem onSelect={() => void revealMessageFile(file.path as string)}>
										{revealLabel()}
									</DropdownMenuItem>
								)}
								{mac && (
									<>
										{(file.kind !== "text" || file.path) && <DropdownMenuSeparator />}
										<DropdownMenuItem onSelect={share}>{t("common.share")}</DropdownMenuItem>
									</>
								)}
							</DropdownMenuContent>
						</DropdownMenu>
					)}
				</div>
				{at > 0 && <StepButton side="previous" onClick={() => step(-1)} />}
				{at < count - 1 && <StepButton side="next" onClick={() => step(1)} />}
			</DialogContent>
		</Dialog>
	);
}
