import { ChevronLeft, ChevronRight, Download, Ellipsis, ImageOff } from "lucide-react";
import {
	createContext,
	type KeyboardEvent,
	type ReactNode,
	use,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
} from "react";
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
	revealPicture,
	savePicture,
	sharePicture,
} from "@/lib/agents/chat/pictureActions";
import { pictureViewerKey } from "@/lib/agents/chat/pictureViewer";
import { t } from "@/lib/i18n";
import type { InlineImage } from "@/lib/ipc";
import { showCopyFailure } from "@/lib/platform/clipboardWrite";
import { showErrorToast, showToast } from "@/lib/toast";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** One picture of a conversation, as the viewer opens it. */
export interface ViewedPicture extends PictureOrigin {
	/** Names it in its conversation: the key its thumbnail has. */
	key: string;
	label: string;
	read(): Promise<InlineImage>;
}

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

/** A conversation's pictures in its order, and the one viewer they open in
 * (#3114): a thumbnail opens it on its picture, and Left and Right step
 * through the rest of the conversation's, across its messages. The list
 * comes from the conversation's data, not from the thumbnails on screen, so
 * the count holds where the timeline renders only the rows near the view. */
export function MessagePictures({
	pictures,
	children,
}: {
	pictures: readonly ViewedPicture[];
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
				<PictureViewer
					pictures={pictures}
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
			<span className="flex size-9 items-center justify-center rounded-full border border-glass-pane-border bg-glass-pane/(--glass-toolbar-alpha) text-foreground shadow-pane-light backdrop-blur transition-colors group-hover/step:bg-glass-tint-hover group-focus-visible/step:ring-3 group-focus-visible/step:ring-ring/50">
				<Icon className="size-5" />
			</span>
		</button>
	);
}

function PictureViewer({
	pictures,
	at,
	open,
	imageOf,
	onStep,
	onClose,
	onClosed,
}: {
	pictures: readonly ViewedPicture[];
	at: number;
	open: boolean;
	imageOf(picture: ViewedPicture): Promise<InlineImage>;
	onStep(index: number): void;
	onClose(): void;
	onClosed(): void;
}) {
	const picture = pictures[at];
	const count = pictures.length;
	const [shown, setShown] = useState<{ key: string; image?: InlineImage }>();
	useEffect(() => {
		let live = true;
		imageOf(picture).then(
			(image) => live && setShown({ key: picture.key, image }),
			() => live && setShown({ key: picture.key }),
		);
		return () => {
			live = false;
		};
	}, [picture, imageOf]);
	const image = shown?.key === picture.key ? shown.image : undefined;
	const failed = shown?.key === picture.key && !image;
	const source = useMemo(() => image && `data:${image.mime};base64,${image.dataB64}`, [image]);
	const mac = isMacPlatform();
	const step = (by: -1 | 1) => {
		const next = at + by;
		if (next >= 0 && next < count) onStep(next);
	};
	const save = () => {
		imageOf(picture)
			.then((bytes) => savePicture(picture, bytes))
			.catch(() => showErrorToast(t("agents.chat.image.saveFailed")));
	};
	const copy = () => {
		copyPicture(imageOf(picture)).then(
			() => showToast(t("common.copiedToClipboard")),
			() => showCopyFailure(),
		);
	};
	const share = () => {
		void imageOf(picture).then((bytes) => sharePicture(picture, bytes));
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
		else if (!image) return;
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
				<DialogTitle className="sr-only">{picture.label}</DialogTitle>
				{source ? (
					<ImageViewerBody key={picture.key} src={source} name={picture.label} />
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
						className="absolute top-3 left-4 text-xs text-muted-foreground tabular-nums"
					>
						{t("agents.chat.image.position", { index: at + 1, count })}
					</span>
				)}
				<div className="absolute top-2.5 right-10 flex items-center gap-0.5">
					<IconButton title={t("common.save")} disabled={!image} onClick={save}>
						<Download />
					</IconButton>
					<DropdownMenu>
						<DropdownMenuTrigger asChild>
							<IconButton title={t("agents.chat.image.more")} disabled={!image}>
								<Ellipsis />
							</IconButton>
						</DropdownMenuTrigger>
						<DropdownMenuContent align="end">
							<DropdownMenuItem onSelect={copy}>{t("agents.chat.image.copy")}</DropdownMenuItem>
							{mac && picture.path && (
								<DropdownMenuItem onSelect={() => void revealPicture(picture.path as string)}>
									{t("sidebar.fileTree.revealInFinder")}
								</DropdownMenuItem>
							)}
							{mac && (
								<>
									<DropdownMenuSeparator />
									<DropdownMenuItem onSelect={share}>{t("common.share")}</DropdownMenuItem>
								</>
							)}
						</DropdownMenuContent>
					</DropdownMenu>
				</div>
				{at > 0 && <StepButton side="previous" onClick={() => step(-1)} />}
				{at < count - 1 && <StepButton side="next" onClick={() => step(1)} />}
			</DialogContent>
		</Dialog>
	);
}
