import {
	ArrowLeft,
	CircleDot,
	ExternalLink,
	FileText,
	GitPullRequest,
	Image as ImageIcon,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { ErrorText } from "@/components/ui/error-text";
import { ScrollArea } from "@/components/ui/scroll-area";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { fileKindLabel, inlineImage, showsInline } from "@/lib/team/attachmentKind";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { ConversationKey, TeamAttachment } from "@/lib/team/teamModel";
import { dayLabel } from "@/lib/team/teamTime";
import { clockTime, daysBefore } from "@/lib/ui/moment";
import { formatBytes } from "@/lib/usage/systemResources";
import {
	canPreviewTextAttachment,
	decodeBase64Utf8,
	extractWorkSideFiles,
	type WorkSideFileItem,
	type WorkSideLinkItem,
} from "@/lib/work/workSideFiles";
import {
	useWorkSideStore,
	type WorkSidePreviewTarget,
} from "@/lib/work/workSideStore";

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
}: {
	conversation?: ConversationKey;
}) {
	const source = useOptionalTeamChannels();
	const previewFile = useWorkSideStore((state) => state.previewFile);
	const openFilePreview = useWorkSideStore((state) => state.openFilePreview);
	const clearFilePreview = useWorkSideStore((state) => state.clearFilePreview);
	const dayStart = useLocalDayTick();

	const messages =
		conversation && source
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

	// Clear preview if the user switches to a different conversation.
	const activePreview =
		conversation && previewFile?.conversation === conversation
			? previewFile
			: null;

	if (activePreview && source) {
		return (
			<FilePreviewPane
				target={activePreview}
				onBack={clearFilePreview}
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
				{t("work.side.files.empty")}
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
										openFilePreview({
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
	| { kind: "text"; text: string }
	| { kind: "external" }
	| { kind: "error" };

function FilePreviewPane({
	target,
	onBack,
	onGoToMessage,
}: {
	target: WorkSidePreviewTarget;
	onBack: () => void;
	onGoToMessage: () => void;
}) {
	const source = useOptionalTeamChannels();
	const { attachment, conversation, seq } = target;
	const isImage = showsInline(attachment);
	const isText = !isImage && canPreviewTextAttachment(attachment);
	const [content, setContent] = useState<PreviewContentState>(() =>
		isImage || isText ? { kind: "loading" } : { kind: "external" },
	);
	const [opening, setOpening] = useState(false);
	const [openFailed, setOpenFailed] = useState(false);

	useEffect(() => {
		setOpenFailed(false);
		if (!isImage && !isText) {
			setContent({ kind: "external" });
			return;
		}
		if (!source) {
			setContent({ kind: "error" });
			return;
		}
		let cancelled = false;
		setContent({ kind: "loading" });
		void source.actions
			.readAttachment(conversation, attachment, seq)
			.then(({ dataB64 }) => {
				if (cancelled) return;
				if (isImage) {
					const checked = inlineImage(attachment, dataB64);
					setContent(
						checked
							? {
									kind: "image",
									src: `data:${checked.mime};base64,${checked.dataB64}`,
								}
							: { kind: "error" },
					);
					return;
				}
				const decoded = decodeBase64Utf8(dataB64);
				setContent(
					decoded !== null ? { kind: "text", text: decoded } : { kind: "error" },
				);
			})
			.catch(() => {
				if (!cancelled) setContent({ kind: "error" });
			});
		return () => {
			cancelled = true;
		};
	}, [source, conversation, attachment, seq, isImage, isText]);

	const openExternally = async () => {
		if (!source || opening) return;
		setOpening(true);
		setOpenFailed(false);
		try {
			await source.actions.openAttachment(conversation, attachment, seq);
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
					onClick={() => void openExternally()}
				>
					<ExternalLink aria-hidden="true" className="size-3.5" />
					{t("work.side.files.open")}
				</Button>
				{openFailed && <ErrorText>{t("team.attachment.notOpened")}</ErrorText>}
			</div>
			<ScrollArea className="min-h-0 flex-1">
				<div className="flex min-h-full flex-col p-4">
					{content.kind === "loading" && (
						<div className="flex flex-1 items-center justify-center gap-2 py-8 text-xs text-muted-foreground">
							<DureLoader size={14} decorative />
							<span>{t("work.conversation.reading")}</span>
						</div>
					)}
					{content.kind === "image" && (
						<div className="flex flex-1 items-center justify-center">
							<img
								src={content.src}
								alt={attachment.name}
								className="max-h-full max-w-full rounded-md border border-glass-hairline object-contain"
							/>
						</div>
					)}
					{content.kind === "text" && (
						<pre className="m-0 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-foreground">
							{content.text}
						</pre>
					)}
					{content.kind === "external" && (
						<div className="flex flex-1 flex-col items-center justify-center gap-2 py-10 text-center">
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
						</div>
					)}
					{content.kind === "error" && (
						<div className="flex flex-1 flex-col items-center justify-center gap-2 py-10 text-center">
							<ErrorText>{t("work.side.files.previewFailed")}</ErrorText>
						</div>
					)}
				</div>
			</ScrollArea>
		</div>
	);
}
