import {
	ArrowLeft,
	CircleDot,
	ExternalLink,
	FileText,
	GitPullRequest,
	Image as ImageIcon,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { TextViewerBody } from "@/components/agents/chat/MessagePictures";
import { ImageViewerBody } from "@/components/files/ImageViewerBody";
import { VideoViewerBody } from "@/components/files/VideoViewerBody";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { viewedText } from "@/components/team/TeamAttachments";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { ErrorText } from "@/components/ui/error-text";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { ShownText } from "@/lib/files/textPreview";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import {
	fileKindLabel,
	inlineImage,
	isMp4Candidate,
	showsInline,
	textPreviewOf,
} from "@/lib/team/attachmentKind";
import { textHead } from "@/lib/team/attachmentTextHeads";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { AttachmentStream, ConversationKey, TeamAttachment, TeamChannelsActions } from "@/lib/team/teamModel";
import { dayLabel } from "@/lib/team/teamTime";
import { clockTime, daysBefore } from "@/lib/ui/moment";
import { formatBytes } from "@/lib/usage/systemResources";
import {
	extractWorkSideFiles,
	type WorkSideFileItem,
	type WorkSideLinkItem,
} from "@/lib/work/workSideFiles";
import type { WorkSidePreviewTarget } from "@/lib/work/workSideStore";

function formatItemTime(atMs: number, nowMs: number): string {
	return daysBefore(atMs, nowMs) === 0
		? clockTime(atMs)
		: dayLabel(atMs, nowMs);
}

function fileDetail(attachment: Pick<TeamAttachment, "name" | "bytes">): string {
	const kind = fileKindLabel(attachment.name);
	const size = formatBytes(attachment.bytes);
	return kind ? `${kind} · ${size}` : size;
}

/** The Files tab of a conversation's right side (#2651): files the agent sent
 * newest first, plus pull request and issue links from its messages. Clicking a
 * file previews it inside this same side with a button to jump to the message
 * that brought it. */
export function WorkSideFiles({
	conversation,
	starting = false,
	previewFile = null,
	onOpenFilePreview,
	onClearFilePreview,
}: {
	conversation?: ConversationKey;
	/** Its backend still starts: messages not here yet are being read. */
	starting?: boolean;
	previewFile?: WorkSidePreviewTarget | null;
	onOpenFilePreview?: (target: WorkSidePreviewTarget) => void;
	onClearFilePreview?: () => void;
}) {
	const source = useOptionalTeamChannels();
	const dayStart = useLocalDayTick();

	const activePreview =
		conversation && previewFile?.conversation === conversation
			? previewFile
			: null;
	// The list is out of view while a file is open.
	const messages =
		!activePreview && conversation && source
			? source.snapshot.messages.get(conversation)
			: undefined;
	const directory = source?.snapshot.directory;
	const viewer = source?.snapshot.viewer;

	const { files, links } = useMemo(
		() =>
			messages && directory
				? extractWorkSideFiles(messages, directory, viewer)
				: { files: [], links: [] },
		[messages, directory, viewer],
	);

	if (activePreview && source) {
		return (
			<FilePreviewPane
				key={JSON.stringify([conversation, activePreview.seq, activePreview.attachment.id])}
				actions={source.actions}
				target={activePreview}
				onBack={() => onClearFilePreview?.()}
				onGoToMessage={() =>
					useChannelsView
						.getState()
						.goToMessage(activePreview.conversation, activePreview.seq)
				}
			/>
		);
	}

	if (files.length === 0 && links.length === 0) {
		return (
			<div
				data-slot="work-side-files"
				className="flex min-h-0 flex-1 items-center justify-center p-6 text-xs text-muted-foreground"
			>
				{t(starting && !messages ? "work.conversation.reading" : "work.side.files.empty")}
			</div>
		);
	}

	void dayStart;
	const nowMs = Date.now();

	return (
		<ScrollArea className="min-h-0 flex-1">
			<div
				data-slot="work-side-files"
				className="flex flex-col gap-5 px-3 py-3"
			>
				{files.length > 0 && conversation && (
					<section className="flex flex-col gap-1">
						<ul className="flex flex-col gap-0.5">
							{files.map((item) => (
								<FileRow
									key={item.key}
									item={item}
									nowMs={nowMs}
									onOpen={() =>
										onOpenFilePreview?.({
											conversation,
											attachment: item.attachment,
											seq: item.seq,
										})
									}
								/>
							))}
						</ul>
					</section>
				)}
				{links.length > 0 && conversation && (
					<section className="flex flex-col gap-1">
						<h2 className="m-0 px-2 pl-7 text-meta font-medium text-muted-foreground">
							{t("work.side.files.links")}
						</h2>
						<ul className="flex flex-col gap-0.5">
							{links.map((link) => (
								<LinkRow
									key={link.key}
									link={link}
									nowMs={nowMs}
									onGoToMessage={() =>
										useChannelsView.getState().goToMessage(conversation, link.seq)
									}
								/>
							))}
						</ul>
					</section>
				)}
			</div>
		</ScrollArea>
	);
}

function FileRow({
	item,
	nowMs,
	onOpen,
}: {
	item: WorkSideFileItem;
	nowMs: number;
	onOpen: () => void;
}) {
	const isImage = showsInline(item.attachment);
	const Icon = isImage ? ImageIcon : FileText;
	return (
		<li>
			<button
				type="button"
				onClick={onOpen}
				className="flex w-full cursor-pointer items-start gap-2.5 rounded-md px-2 py-2 text-left transition-colors outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50"
			>
				<Icon
					aria-hidden="true"
					className="mt-0.5 size-3.5 shrink-0 text-muted-foreground"
				/>
				<div className="flex min-w-0 flex-1 flex-col gap-0.5">
					<div className="flex min-w-0 items-baseline gap-2">
						<span className="min-w-0 flex-1 truncate text-xs text-foreground">
							{item.attachment.name}
						</span>
						<span className="shrink-0 text-meta text-muted-foreground tabular-nums">
							{formatItemTime(item.createdAtMs, nowMs)}
						</span>
					</div>
					<span className="text-meta text-muted-foreground tabular-nums">
						{fileDetail(item.attachment)}
					</span>
				</div>
			</button>
		</li>
	);
}

function LinkRow({
	link,
	nowMs,
	onGoToMessage,
}: {
	link: WorkSideLinkItem;
	nowMs: number;
	onGoToMessage: () => void;
}) {
	const Icon = link.kind === "pr" ? GitPullRequest : CircleDot;
	const label =
		link.kind === "pr"
			? t("work.side.team.pr", { number: link.number })
			: `#${link.number}`;
	return (
		<li className="group/link relative rounded-md transition-colors hover:bg-glass-tint-hover">
			<button
				type="button"
				onClick={() => void openExternalUrl(link.url)}
				className="flex w-full cursor-pointer items-start gap-2.5 rounded-md px-2 py-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
			>
				<Icon
					aria-hidden="true"
					className="mt-0.5 size-3.5 shrink-0 text-muted-foreground"
				/>
				<div className="flex min-w-0 flex-1 flex-col gap-0.5">
					<div className="flex min-w-0 items-baseline gap-2">
						<span className="min-w-0 flex-1 truncate text-xs text-foreground tabular-nums">
							{label}
						</span>
						<span className="shrink-0 text-meta text-muted-foreground tabular-nums">
							{formatItemTime(link.createdAtMs, nowMs)}
						</span>
					</div>
					<span className="truncate text-meta text-muted-foreground">
						{`${link.owner}/${link.repo}`}
					</span>
				</div>
			</button>
			<button
				type="button"
				onClick={(event) => {
					event.stopPropagation();
					onGoToMessage();
				}}
				className="absolute top-1.5 right-2 rounded px-1.5 py-0.5 text-[10px] text-muted-foreground opacity-0 transition-opacity hover:bg-background/80 hover:text-foreground focus-visible:opacity-100 group-hover/link:opacity-100"
			>
				{t("work.side.files.goToMessage")}
			</button>
		</li>
	);
}

type PreviewContentState =
	| { kind: "loading" }
	| { kind: "image"; src: string }
	| { kind: "text"; text: ShownText }
	| { kind: "external" }
	| { kind: "error" };

// The snapshot changes as agents work. Only a new reader or file should
// restart a read and replace the viewer the person has zoomed or scrolled.
function FilePreviewPane({
	actions,
	target,
	onBack,
	onGoToMessage,
}: {
	actions: TeamChannelsActions;
	target: WorkSidePreviewTarget;
	onBack: () => void;
	onGoToMessage: () => void;
}) {
	const { attachment, conversation, seq } = target;
	const isImage = showsInline(attachment);
	const isVideo = isMp4Candidate(attachment);
	const isText = !isImage && textPreviewOf(attachment) !== undefined;
	const viewed = useMemo(
		() => isText ? viewedText(actions, conversation, seq, attachment) : null,
		[isText, actions, conversation, seq, attachment],
	);
	const head = useMemo(
		() => isText ? textHead(actions, conversation, seq, attachment) : null,
		[isText, actions, conversation, seq, attachment],
	);
	const [content, setContent] = useState<PreviewContentState>(() => {
		if (head?.done) return { kind: "text", text: head.done };
		return isImage || isText ? { kind: "loading" } : { kind: "external" };
	});
	const [opening, setOpening] = useState(false);
	const [openFailed, setOpenFailed] = useState(false);

	useEffect(() => {
		setOpenFailed(false);
		if (!isImage && !isText) {
			setContent({ kind: "external" });
			return;
		}
		let cancelled = false;
		if (isImage) {
			setContent({ kind: "loading" });
			void actions
				.readAttachment(conversation, attachment, seq)
				.then(({ dataB64 }) => {
					if (cancelled) return;
					const checked = inlineImage(attachment, dataB64);
					setContent(
						checked
							? {
									kind: "image",
									src: `data:${checked.mime};base64,${checked.dataB64}`,
								}
							: { kind: "error" },
					);
				})
				.catch(() => {
					if (!cancelled) setContent({ kind: "error" });
				});
			return () => {
				cancelled = true;
			};
		}
		if (!head) {
			setContent({ kind: "error" });
			return;
		}
		if (head.done) {
			setContent({ kind: "text", text: head.done });
			return;
		}
		setContent({ kind: "loading" });
		void head.promise
			.then((text) => {
				if (cancelled) return;
				setContent(
					text ? { kind: "text", text } : { kind: "external" },
				);
			})
			.catch(() => {
				if (!cancelled) setContent({ kind: "error" });
			});
		return () => {
			cancelled = true;
		};
	}, [actions, conversation, attachment, seq, isImage, isText, head]);

	const open = async (target?: "default") => {
		if (opening) return;
		setOpening(true);
		setOpenFailed(false);
		try {
			await actions.openAttachment(conversation, attachment, seq, target);
		} catch {
			setOpenFailed(true);
		} finally {
			setOpening(false);
		}
	};

	return (
		<div
			data-slot="work-side-file-preview"
			className="flex min-h-0 flex-1 flex-col"
		>
			<div className="flex shrink-0 items-center gap-2 border-b border-glass-hairline px-3 py-2">
				<button
					type="button"
					onClick={onBack}
					className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-1 text-xs text-muted-foreground transition-colors hover:bg-glass-tint-hover hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
				>
					<ArrowLeft aria-hidden="true" className="size-3.5" />
					<span>{t("work.side.tab.files")}</span>
				</button>
				<div className="min-w-0 flex-1">
					<div className="truncate text-xs font-medium text-foreground">
						{attachment.name}
					</div>
					<div className="text-meta text-muted-foreground tabular-nums">
						{fileDetail(attachment)}
					</div>
				</div>
			</div>
			<div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-glass-hairline px-3 py-2">
				<Button
					type="button"
					variant="outline"
					size="sm"
					onClick={onGoToMessage}
				>
					{t("work.side.files.goToMessage")}
				</Button>
				<Button
					type="button"
					variant="outline"
					size="sm"
					disabled={opening}
					onClick={() => void open()}
				>
					{!isVideo && <ExternalLink aria-hidden="true" className="size-3.5" />}
					{isVideo ? t("work.side.files.openWindow") : t("work.side.files.open")}
				</Button>
				{isVideo && (
					<Button
						type="button"
						variant="outline"
						size="sm"
						disabled={opening}
						onClick={() => void open("default")}
					>
						<ExternalLink aria-hidden="true" className="size-3.5" />
						{t("panels.fileViewer.openInDefaultApp")}
					</Button>
				)}
				{openFailed && <ErrorText>{t("team.attachment.notOpened")}</ErrorText>}
			</div>
			<div className="flex min-h-0 flex-1 flex-col overflow-hidden">
				{content.kind === "loading" && (
					<div className="flex flex-1 items-center justify-center gap-2 p-6 text-xs text-muted-foreground">
						<DureLoader size={14} decorative />
						<span>{t("work.conversation.reading")}</span>
					</div>
				)}
				{content.kind === "image" && (
					<div className="min-h-0 flex-1 overflow-hidden">
						<ImageViewerBody
							key={attachment.id}
							src={content.src}
							name={attachment.name}
						/>
					</div>
				)}
				{content.kind === "text" && viewed && (
					<TextViewerBody
						key={attachment.id}
						file={viewed}
						text={content.text}
						className={viewed.preview === "html" ? "p-0" : "p-4"}
						wrap={false}
						flush={viewed.preview === "html"}
					/>
				)}
				{content.kind === "external" && (isVideo && actions.streamVideo ? (
					<VideoAttachment stream={actions.streamVideo} target={target} />
				) : (
					<FileDetails attachment={attachment} />
				))}
				{content.kind === "error" && (
					<div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
						<ErrorText>{t("work.side.files.previewFailed")}</ErrorText>
					</div>
				)}
			</div>
		</div>
	);
}

function FileDetails({ attachment, failed }: { attachment: TeamAttachment; failed?: boolean }) {
	return (
		<div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
			<FileText
				aria-hidden="true"
				className="size-8 text-muted-foreground"
			/>
			<p className="m-0 text-xs font-medium text-foreground">
				{attachment.name}
			</p>
			<p className="m-0 text-meta text-muted-foreground tabular-nums">
				{fileDetail(attachment)}
			</p>
			{failed && <p role="status" className="text-meta text-muted-foreground">{t("work.side.files.cannotPlay")}</p>}
		</div>
	);
}

function VideoAttachment({ stream, target }: {
	stream: NonNullable<TeamChannelsActions["streamVideo"]>;
	target: WorkSidePreviewTarget;
}) {
	const { conversation, attachment, seq } = target;
	const [player, setPlayer] = useState<AttachmentStream>();
	const [failed, setFailed] = useState(false);
	const played = useRef(false);
	useEffect(() => {
		if (failed) return;
		let closed = false;
		let current: AttachmentStream | undefined;
		setPlayer(undefined);
		void stream(conversation, attachment, seq).then((opened) => {
			if (closed) return opened.release();
			current = opened;
			setPlayer(opened);
		}).catch(() => {
			if (!closed) setFailed(true);
		});
		return () => {
			closed = true;
			current?.release();
		};
	}, [stream, conversation, attachment, seq, failed]);

	if (failed) return <FileDetails attachment={attachment} failed={played.current} />;
	return (
		<div className="flex min-h-0 flex-1 flex-col items-center justify-center p-4">
			{player ? (
				<VideoViewerBody
					src={player.src}
					name={attachment.name}
					onPlay={() => { played.current = true; }}
					onError={() => setFailed(true)}
				/>
			) : (
				<DureLoader size={14} label={t("work.conversation.reading")} />
			)}
		</div>
	);
}
