import { useEffect, useMemo, useRef, useState } from "react";
import { useAgentConversationLabel } from "@/components/agents/chat/useAgentConversationLabel";
import {
	Tooltip,
	TooltipContent,
	TooltipTrigger,
} from "@/components/ui/tooltip";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	formatContextTokens,
	observedContextUsage,
} from "@/lib/agents/chat/contextUsage";
import { humanizeModelId } from "@/lib/agents/providerModels";
import { t } from "@/lib/i18n";
import { lastInputMovedFocus } from "@/lib/ui/inputModality";
import { cn } from "@/lib/utils";

const TOOLTIP_OPEN_DELAY_MS = 100;
const RING_RADIUS = 5.5;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

function ContextRing({
	percent,
	stale = false,
}: {
	percent: number | null;
	stale?: boolean;
}) {
	const clamped =
		percent === null ? 0 : Math.min(100, Math.max(0, percent));
	const dashOffset = RING_CIRCUMFERENCE * (1 - clamped / 100);
	return (
		<svg
			aria-hidden="true"
			viewBox="0 0 16 16"
			className="size-3.5 shrink-0"
		>
			<circle
				cx="8"
				cy="8"
				r={RING_RADIUS}
				fill="none"
				stroke="currentColor"
				strokeWidth="1.75"
				strokeDasharray={stale ? "2 2" : undefined}
				className={stale ? "opacity-45" : "opacity-20"}
			/>
			{!stale && clamped > 0 && (
				<circle
					cx="8"
					cy="8"
					r={RING_RADIUS}
					fill="none"
					stroke="currentColor"
					strokeWidth="1.75"
					strokeLinecap="round"
					strokeDasharray={RING_CIRCUMFERENCE}
					strokeDashoffset={dashOffset}
					transform="rotate(-90 8 8)"
				/>
			)}
		</svg>
	);
}

/** Calm context-window occupancy indicator beside the Chat send action.
 * Renders only when the connected runtime reported authoritative usage and
 * capacity for this exact conversation; omits missing readings and clears
 * stale numbers after summarization or a model change. Never blocks sending. */
export function ChatContextIndicator({
	session,
	hidden = false,
}: {
	session: Pick<AgentChatSessionView, "page" | "draftIdentity">;
	hidden?: boolean;
}) {
	const { page, draftIdentity } = session;
	const rows = page?.rows;
	const binding = page?.binding;
	const bindingAgentId = binding?.agentId;
	const bindingSessionId = binding?.interactionSessionId;
	const draftAgentId = draftIdentity.agentId;
	const draftSessionId = draftIdentity.interactionSessionId;
	const usage = useMemo(
		() =>
			hidden || !rows || !bindingAgentId || !bindingSessionId
				? null
				: observedContextUsage({
						page: {
							binding: {
								agentId: bindingAgentId,
								interactionSessionId: bindingSessionId,
							},
							rows,
						},
						draftIdentity: {
							agentId: draftAgentId,
							interactionSessionId: draftSessionId,
						},
					}),
		[hidden, rows, bindingAgentId, bindingSessionId, draftAgentId, draftSessionId],
	);
	const conversationLabel = useAgentConversationLabel(draftAgentId, rows);
	const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
	const [hovered, setHovered] = useState(false);
	const [pinned, setPinned] = useState(false);
	const openTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
	const clearOpenTimer = () => {
		if (openTimer.current !== undefined) clearTimeout(openTimer.current);
		openTimer.current = undefined;
	};
	useEffect(() => clearOpenTimer, []);

	const conversationKey = `${draftIdentity.agentId}:${draftIdentity.interactionSessionId}`;
	useEffect(() => {
		clearOpenTimer();
		setHovered(false);
		setPinned(false);
	}, [conversationKey]);

	useEffect(() => {
		if (!pinned || !trigger) return;
		const doc = trigger.ownerDocument;
		const onPointerDown = (event: PointerEvent) => {
			if (event.target instanceof Node && trigger.contains(event.target)) {
				return;
			}
			setPinned(false);
		};
		const onKeyDown = (event: KeyboardEvent) => {
			if (event.key === "Escape") setPinned(false);
		};
		doc.addEventListener("pointerdown", onPointerDown, true);
		doc.addEventListener("keydown", onKeyDown);
		return () => {
			doc.removeEventListener("pointerdown", onPointerDown, true);
			doc.removeEventListener("keydown", onKeyDown);
		};
	}, [pinned, trigger]);

	if (!usage) return null;

	const open = hovered || pinned;
	const conversationText =
		conversationLabel ?? t("agents.chat.context.currentConversation");

	const label =
		usage.status === "available"
			? usage.overCapacity
				? t("agents.chat.context.full")
				: t("agents.chat.context.label", { percent: usage.usedPercent })
			: t("agents.chat.context.unavailable");

	const modelDisplay =
		usage.status === "available" && usage.model
			? humanizeModelId(usage.model)
			: null;
	const scopeLine = modelDisplay
		? `${conversationText} · ${modelDisplay}`
		: conversationText;

	const tokensLine =
		usage.status === "available"
			? usage.overCapacity
				? t("agents.chat.context.tokensOver", {
						used: formatContextTokens(usage.usedTokens),
						capacity: formatContextTokens(usage.capacityTokens),
					})
				: t("agents.chat.context.tokens", {
						used: formatContextTokens(usage.usedTokens),
						capacity: formatContextTokens(usage.capacityTokens),
						remaining: formatContextTokens(usage.remainingTokens),
					})
			: usage.reason === "summarized"
				? t("agents.chat.context.staleSummarized")
				: t("agents.chat.context.staleModelChanged");

	const toneClass =
		usage.status === "available"
			? usage.tone === "danger"
				? "text-destructive hover:text-destructive"
				: usage.tone === "high"
					? "text-foreground"
					: "text-muted-foreground hover:text-foreground"
			: "text-muted-foreground/80 hover:text-foreground";

	return (
		<Tooltip open={open}>
			<TooltipTrigger asChild>
				<button
					ref={setTrigger}
					type="button"
					data-slot="chat-context-indicator"
					data-context-status={usage.status}
					aria-label={label}
					aria-expanded={open}
					title=""
					className={cn(
						"flex h-6 shrink-0 items-center gap-1 rounded-md px-1.5 text-[0.8em] tabular-nums outline-none transition-colors hover:bg-glass-tint-hover focus-visible:ring-3 focus-visible:ring-ring/50",
						toneClass,
					)}
					onClick={() => {
						clearOpenTimer();
						setPinned((current) => !current);
					}}
					onPointerEnter={() => {
						clearOpenTimer();
						openTimer.current = setTimeout(
							() => setHovered(true),
							TOOLTIP_OPEN_DELAY_MS,
						);
					}}
					onPointerLeave={() => {
						clearOpenTimer();
						setHovered(false);
					}}
					onFocus={(event) => {
						if (lastInputMovedFocus(event.currentTarget.ownerDocument)) {
							setHovered(true);
						}
					}}
					onBlur={() => {
						clearOpenTimer();
						setHovered(false);
					}}
				>
					<ContextRing
						percent={usage.status === "available" ? usage.usedPercent : null}
						stale={usage.status !== "available"}
					/>
					<span>
						{usage.status === "available"
							? t("agents.chat.context.compact", {
									percent: usage.usedPercent,
								})
							: "—"}
					</span>
				</button>
			</TooltipTrigger>
			<TooltipContent
				side="top"
				align="end"
				container={trigger?.ownerDocument.body}
				description={
					<span className="grid gap-0.5">
						<span className="truncate font-medium text-primary-foreground/90">
							{scopeLine}
						</span>
						<span className="tabular-nums">{tokensLine}</span>
						{usage.status === "available" && (
							<span className="text-primary-foreground/60">
								{t("agents.chat.context.conversationNote")}
							</span>
						)}
					</span>
				}
			>
				{label}
			</TooltipContent>
		</Tooltip>
	);
}
