import { Check, History, Plus } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { DureLoader } from "@/components/ui/dure-loader";
import { Titled } from "@/components/ui/tooltip";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import type { Conversation } from "@/lib/ipc";
import { lastInputMovedFocus } from "@/lib/ui/inputModality";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { cn } from "@/lib/utils";

export type AgentConversationTarget =
	| { kind: "id"; id: string }
	| { kind: "fresh" }
	| { kind: "continue" };

/** What a list of an Agent's conversations shows and does. */
export interface AgentConversationList {
	activeConversationId: string | null;
	conversations: Conversation[] | null;
	disabled: boolean;
	disabledTitle: string;
	freshDisabled?: boolean;
	freshLabel?: string;
	/** Where not all of it can work: only the Agent's own conversation, which
	 * `reason` says above the list, or only a fresh one or only the others,
	 * and then the rest isn't there. */
	only?: { own: string; reason: string } | "fresh" | "conversations";
	/** The choice under way: its entry shows that, and no other starts. */
	choosing?: AgentConversationTarget;
	onError(error: unknown): void;
	onSwitch(target: AgentConversationTarget): Promise<void>;
	resumeLabel?: string;
}

/** One conversation of the list. Its title takes up to two lines, and all it
 * needs while the keyboard is on it: a hover title can't be reached with keys,
 * and a tooltip closes as the list scrolls to the entry. */
function ConversationItem({
	active,
	busy,
	conversation,
	disabled,
	disabledTitle,
	onChoose,
	reasonId,
	resumeLabel,
}: {
	active: boolean;
	/** It was chosen, and what follows isn't known yet. */
	busy: boolean;
	conversation: Conversation;
	disabled: boolean;
	disabledTitle: string;
	onChoose(event: Event): void;
	/** The text that says why it can't be chosen. */
	reasonId?: string;
	resumeLabel: string;
}) {
	const item = useRef<HTMLDivElement>(null);
	const [whole, setWhole] = useState(false);
	// The list scrolled to the entry before its title grew.
	useLayoutEffect(() => {
		if (whole) item.current?.scrollIntoView?.({ block: "nearest" });
	}, [whole]);
	return (
		<DropdownMenuItem
			ref={item}
			className="flex items-start gap-2"
			disabled={disabled || active}
			aria-busy={busy || undefined}
			aria-describedby={reasonId}
			title={disabled ? disabledTitle : conversation.title}
			onBlur={() => setWhole(false)}
			onSelect={onChoose}
			onFocus={(event) => setWhole(lastInputMovedFocus(event.currentTarget.ownerDocument))}
		>
			<span className="mt-0.5 w-3 shrink-0">
				{active && <Check className="text-status-run" />}
			</span>
			<span className="min-w-0 flex-1">
				<span className={cn("text-xs whitespace-normal wrap-anywhere", whole ? "block" : "line-clamp-2")}>
					{conversation.title}
				</span>
				<span className="block font-mono text-[10px] text-muted-foreground">
					{formatRelativeAge(conversation.mtime * 1000)}
				</span>
			</span>
			{busy && <DureLoader decorative className="shrink-0 self-center" />}
			{!active && !busy && !reasonId && (
				<span className="shrink-0 self-center rounded bg-accent/70 px-1 py-0.5 text-[9px] leading-none text-muted-foreground">
					{resumeLabel}
				</span>
			)}
		</DropdownMenuItem>
	);
}

/** An Agent's conversations as the entries of a menu: the pane's own, and the
 * submenu in the title menu of a Work conversation. */
export function AgentConversationItems({
	activeConversationId,
	choosing,
	conversations,
	disabled,
	disabledTitle,
	freshDisabled = disabled,
	freshLabel = t("common.newConversation"),
	only,
	onError,
	onSwitch,
	resumeLabel = t("agents.conversation.resume"),
}: AgentConversationList) {
	const reasonId = useId();
	const own = typeof only === "object" ? only : undefined;
	const freshBusy = choosing?.kind === "fresh";
	const choose = (event: Event, target: AgentConversationTarget) => {
		event.preventDefault();
		if (!choosing) void onSwitch(target).catch(onError);
	};
	// The menu stays while a choice is under way, and closes with its end.
	const closes = useRef<HTMLDivElement>(null);
	const chosen = useRef(false);
	useEffect(() => {
		if (chosen.current && !choosing) closes.current?.click();
		chosen.current = choosing !== undefined;
	}, [choosing]);
	return (
		<>
			{/* A press on an entry is what closes the whole menu, wherever these
			 * entries are in it. */}
			<DropdownMenuItem ref={closes} hidden />
			{own && (
				<div id={reasonId} className="px-2 py-1.5 text-xs text-muted-foreground">
					{own.reason}
				</div>
			)}
			{only !== "conversations" && (
				<DropdownMenuItem
					disabled={!freshBusy && (disabled || freshDisabled || own !== undefined)}
					aria-busy={freshBusy || undefined}
					aria-describedby={own && reasonId}
					title={disabled || freshDisabled ? disabledTitle : undefined}
					onSelect={(event) => choose(event, { kind: "fresh" })}
				>
					{freshBusy ? <DureLoader decorative /> : <Plus className="size-4" />}
					{freshLabel}
				</DropdownMenuItem>
			)}
			{only === undefined || own ? <DropdownMenuSeparator /> : null}
			{only !== "fresh" && (
				<>
					<DropdownMenuLabel className="text-[10px] text-muted-foreground">
						{t("agents.conversation.recent")} {conversations ? `(${conversations.length})` : "…"}
					</DropdownMenuLabel>
					{conversations === null && (
						<div className="px-2 py-2 text-xs text-muted-foreground">
							{t("common.loading")}
						</div>
					)}
					{conversations?.length === 0 && (
						<div className="px-2 py-2 text-xs text-muted-foreground">
							{t("agents.conversation.noPrevious")}
						</div>
					)}
					{conversations?.map((conversation) => {
						const busy =
							choosing?.kind === "id" && choosing.id === conversation.id;
						const refused = own !== undefined && own.own !== conversation.id;
						return (
							<ConversationItem
								key={conversation.id}
								active={activeConversationId === conversation.id}
								busy={busy}
								conversation={conversation}
								disabled={!busy && (disabled || refused)}
								disabledTitle={disabled ? disabledTitle : (own?.reason ?? "")}
								reasonId={refused ? reasonId : undefined}
								onChoose={(event) =>
									choose(event, { kind: "id", id: conversation.id })
								}
								resumeLabel={resumeLabel}
							/>
						);
					})}
				</>
			)}
		</>
	);
}

export function AgentConversationMenu({
	hiddenTrigger = false,
	onLoad,
	onOpenChange,
	open,
	triggerTitle = t("agents.conversation.recoverExited"),
	...list
}: AgentConversationList & {
	/** 트리거를 숨기고 앵커로만 쓴다 — 열기는 controlled open이 담당
	 *  (pane 톱바 ⋮ 항목에서 신호로 연다, 사용자 요청 2026-08-01). */
	hiddenTrigger?: boolean;
	onLoad(): void;
	onOpenChange?(open: boolean): void;
	open?: boolean;
	triggerTitle?: string;
}) {
	const { disabled, disabledTitle } = list;
	return (
		<DropdownMenu
			{...(open === undefined ? {} : { open })}
			onOpenChange={(next) => {
				if (next) onLoad();
				onOpenChange?.(next);
			}}
		>
			<Titled title={hiddenTrigger ? undefined : disabled ? disabledTitle : triggerTitle}>
				<DropdownMenuTrigger asChild>
					<button
						type="button"
						className={
							hiddenTrigger
								? "pointer-events-none size-0 overflow-hidden p-0 opacity-0"
								: "flex size-6 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50"
						}
						disabled={disabled}
						tabIndex={hiddenTrigger ? -1 : undefined}
						aria-hidden={hiddenTrigger || undefined}
						aria-label={hiddenTrigger ? undefined : triggerTitle}
					>
						<History className="size-3.5" />
					</button>
				</DropdownMenuTrigger>
			</Titled>
			<DropdownMenuContent
				align="end"
				className="max-h-96 w-80 overflow-y-auto"
			>
				<AgentConversationItems {...list} />
			</DropdownMenuContent>
		</DropdownMenu>
	);
}
