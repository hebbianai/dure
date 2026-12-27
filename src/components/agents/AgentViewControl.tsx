import {
	ChevronDown,
	Clock3,
	MessageSquareText,
	ScrollText,
	SquareTerminal,
	X,
	Zap,
} from "lucide-react";
import { useContext, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { DureLoader } from "@/components/ui/dure-loader";
import { ErrorText } from "@/components/ui/error-text";
import { ToolbarNotice, ToolbarNoticeLine } from "@/components/ui/toolbar-notice";
import {
	ToolbarControl,
	type ToolbarControlReveal,
} from "@/components/ui/toolbar-control";
import type {
	NativeAgentViewPort,
	NativeAgentViewV1,
	WaitingChatMove,
} from "@/lib/agents/chatHandover";
import { useChatHandoverInFlight } from "@/lib/agents/chatHandoverRuntime";
import { credentialSwitchFailureClause } from "@/lib/agents/credentialSwitchFailureDescription";
import { t } from "@/lib/i18n";
import {
	agentRuntimeTransitionFailure,
	type DureAgentRuntimeTransitionFailureV1,
} from "@/lib/ipc/dureAgentRuntime";
import { cn } from "@/lib/utils";

type ViewChoice = NativeAgentViewV1 | "chat";

function failureText(failure: DureAgentRuntimeTransitionFailureV1): string {
	if (failure.sentence) return failure.sentence;
	return failure.code !== undefined && failure.reason !== undefined
		? t("agents.runtime.switchToChatFailedReason", {
				code: failure.code,
				reason: failure.reason,
			})
		: t("agents.runtime.switchToChatFailed");
}

/** The one View control of a native Terminal Agent: the terminal itself, the
 * observer Conversation, or a move into Chat. Chat is the primary action; a
 * busy agent keeps working and switches at its next idle turn boundary.
 * Stopping the turn to switch now is an explicit secondary choice. Every move
 * runs through `port`, so the pane and its large window change one runtime. */
export function AgentViewControl({
	agentId,
	view,
	pending,
	conversationOffered,
	conversationAvailable,
	chatAvailable,
	disabled = false,
	disabledTitle,
	chatDisabledTitle,
	port,
	onSwitchingChange,
	reveal = 4,
	direct = false,
}: {
	agentId: string;
	/** The observer view currently presented. */
	view: NativeAgentViewV1;
	/** The move into Chat that waits for the agent's rest, or the one that
	 * ended without applying. */
	pending?: WaitingChatMove;
	conversationOffered: boolean;
	conversationAvailable: boolean;
	chatAvailable: boolean;
	disabled?: boolean;
	disabledTitle?: string;
	/** Why Chat cannot be chosen right now, when it cannot. */
	chatDisabledTitle?: string;
	port: NativeAgentViewPort;
	onSwitchingChange?(switching: boolean): void;
	reveal?: ToolbarControlReveal;
	/** One press goes to the other of terminal and conversation, and the icon is
	 * named for where it goes; the menu stands beside it for the move into Chat. */
	direct?: boolean;
}) {
	const inFlight = useChatHandoverInFlight(agentId);
	const [requesting, setRequesting] = useState(false);
	const [failure, setFailure] =
		useState<DureAgentRuntimeTransitionFailureV1 | null>(null);
	const [confirmDiscard, setConfirmDiscard] = useState(false);
	const switching = requesting || inFlight;

	const run = <T,>(action: () => Promise<T>, onDone?: (result: T) => void) => {
		if (switching) return;
		setRequesting(true);
		onSwitchingChange?.(true);
		setFailure(null);
		void action()
			.then((result) => onDone?.(result))
			.catch((cause) => setFailure(agentRuntimeTransitionFailure(cause)))
			.finally(() => {
				setRequesting(false);
				onSwitchingChange?.(false);
			});
	};

	const choose = (next: ViewChoice) => {
		if (next === "chat") {
			if (pending && pending.cause === undefined) return;
			// A backend that keeps no move refuses a working agent's: that is
			// said as busy, and nothing is shown waiting (#3902).
			run(
				() => port.requestChat(),
				(outcome) => {
					if (outcome === "busy") {
						setFailure({ sentence: t("agents.runtime.busyRefusedDetail") });
					}
				},
			);
			return;
		}
		// Choosing a terminal view again is the user changing their mind about
		// a scheduled move; it must not leave a switch armed behind the menu.
		setFailure(null);
		void (pending ? port.cancelChat() : Promise.resolve())
			.then(() => port.setView(next))
			.catch((cause) => setFailure(agentRuntimeTransitionFailure(cause)));
	};

	const viewLabel = t("agents.runtime.viewLabel");
	const chatName = t("agents.runtime.chatTarget");
	const viewName =
		view === "conversation"
			? t("agents.nativeChat.conversation")
			: t("common.terminal");
	const pendingFailed = pending?.cause !== undefined;
	// Only the agent's scheduled prompts are left: there is no turn to stop,
	// and switching now ends them, also after a move that ended.
	const endsScheduled = pending?.scheduled === true;
	// A move that waits has the colour of the pills' clock; red says only
	// that it failed.
	const pendingTone = pendingFailed ? "text-destructive" : "text-amber-500";
	const status = switching
		? undefined
		: pending
			? pendingFailed
				? t("agents.runtime.scheduledSwitchFailedStatus")
				: pending.scheduled
					? t("agents.runtime.waitsForScheduledPrompts")
					: t("agents.runtime.switchesWhenIdle")
			: undefined;
	const title = switching
		? t("agents.runtime.switchingToChat")
		: pending
			? pendingFailed
				? t("agents.runtime.scheduledSwitchFailed", {
						error: credentialSwitchFailureClause(pending.cause),
					})
				: pending.scheduled
					? t("agents.runtime.chatWaitsForScheduledTitle")
					: t("agents.runtime.chatWhenIdleTitle")
			: failure
				? failureText(failure)
				: (disabledTitle ?? `${viewLabel}: ${viewName}`);
	const icon = switching ? (
		<DureLoader size={14} decorative />
	) : pending ? (
		<Clock3 className={cn("size-3.5 shrink-0", pendingTone)} />
	) : view === "conversation" ? (
		<ScrollText className="size-3.5 shrink-0" />
	) : (
		<SquareTerminal className="size-3.5 shrink-0" />
	);
	const display = switching
		? t("agents.runtime.switchingToChat")
		: pending
			? chatName
			: viewName;

	const wordsBelow = useContext(ToolbarNoticeLine) !== undefined;
	const words = wordsBelow && switching ? t("agents.runtime.switchingToChat") : status;
	const statusWords = words && (
		<span
			role="status"
			aria-live="polite"
			className={cn("text-[10px]", pendingTone)}
		>
			{words}
		</span>
	);
	const goesTo =
		direct && conversationAvailable && !pending && !switching
			? view === "conversation"
				? ({ view: "terminal", name: t("agents.runtime.showTerminal"), Icon: SquareTerminal } as const)
				: ({ view: "conversation", name: t("agents.runtime.showConversation"), Icon: ScrollText } as const)
			: undefined;

	return (
		<>
			<div className="flex min-w-0 items-center gap-0.5">
				{goesTo && (
					<ToolbarControl
						data-slot="agent-view-switch"
						label={goesTo.name}
						title={disabledTitle}
						icon={<goesTo.Icon className="size-3.5 shrink-0" />}
						disabled={disabled}
						onClick={() => choose(goesTo.view)}
					/>
				)}
				{(!goesTo || chatAvailable) && (
				<DropdownMenu>
					<DropdownMenuTrigger asChild disabled={disabled || switching}>
						{goesTo ? (
							<ToolbarControl
								label={viewLabel}
								title={title}
								icon={<ChevronDown className="size-3 shrink-0" />}
								data-view-state={view}
								className="-ml-0.5 min-w-4 px-0.5"
							/>
						) : (
						<ToolbarControl
							label={viewLabel}
							title={title}
							icon={icon}
							reveal={reveal}
							aria-busy={switching}
							data-view-state={
								switching
									? "switching"
									: pending
										? pendingFailed
											? "error"
											: "pending"
										: view
							}
							status={wordsBelow ? undefined : statusWords}
							// What the move waits for is read whole: only a bare view
							// name is cut to the control's width.
							className={cn(!(status && !wordsBelow) && "max-w-[180px]")}
						>
							<span className="truncate">{display}</span>
						</ToolbarControl>
						)}
					</DropdownMenuTrigger>
					<DropdownMenuContent align="end" className="w-60">
						{pending && (
							<DropdownMenuLabel
								className={cn(
									"whitespace-normal text-xs",
									pendingFailed ? "text-destructive" : "text-muted-foreground",
								)}
							>
								{title}
							</DropdownMenuLabel>
						)}
						<DropdownMenuRadioGroup
							value={pending ? "chat" : view}
							onValueChange={(next) => choose(next as ViewChoice)}
						>
							<DropdownMenuRadioItem value="terminal">
								<SquareTerminal />
								<span className="text-xs">{t("common.terminal")}</span>
							</DropdownMenuRadioItem>
							{conversationOffered && (
								<DropdownMenuRadioItem
									value="conversation"
									disabled={!conversationAvailable}
								>
									<ScrollText />
									<span className="text-xs">
										{t("agents.nativeChat.conversation")}
									</span>
								</DropdownMenuRadioItem>
							)}
							{chatAvailable && (
								<DropdownMenuRadioItem
									value="chat"
									disabled={chatDisabledTitle !== undefined}
									title={chatDisabledTitle}
								>
									<MessageSquareText />
									<span className="text-xs">{chatName}</span>
								</DropdownMenuRadioItem>
							)}
						</DropdownMenuRadioGroup>
						{pending && (
							<>
								<DropdownMenuSeparator />
								<DropdownMenuItem onSelect={() => setConfirmDiscard(true)}>
									<Zap />
									{/* An act is read whole: a long one wraps. */}
									<span className="text-xs whitespace-normal">
										{t(
											endsScheduled
												? "agents.runtime.endScheduledAndSwitchNow"
												: "agents.runtime.interruptAndSwitchNow",
										)}
									</span>
								</DropdownMenuItem>
								<DropdownMenuItem
									onSelect={() => {
										void port
											.cancelChat()
											.catch((cause) =>
												setFailure(agentRuntimeTransitionFailure(cause)),
											);
									}}
								>
									<X />
									<span className="text-xs whitespace-normal">
										{/* A move that ended is no longer scheduled: the
										    act says where the person stays. */}
										{pendingFailed
											? t("agents.runtime.stayInView", { view: viewName })
											: t("agents.runtime.cancelScheduledSwitch")}
									</span>
								</DropdownMenuItem>
							</>
						)}
					</DropdownMenuContent>
				</DropdownMenu>
				)}
				{wordsBelow && <ToolbarNotice>{statusWords}</ToolbarNotice>}
				{!confirmDiscard && failure && (
					<ToolbarNotice>
						<ErrorText
							className={cn("text-[10px]", !wordsBelow && "max-w-40 truncate")}
							title={failureText(failure)}
						>
							{failureText(failure)}
						</ErrorText>
					</ToolbarNotice>
				)}
			</div>
			<Dialog
				open={confirmDiscard}
				onOpenChange={(open) => {
					if (!open && !switching) {
						setConfirmDiscard(false);
						setFailure(null);
					}
				}}
			>
				<DialogContent className="sm:max-w-md">
					<DialogHeader>
						<DialogTitle>
							{t("agents.runtime.discardSourceTitle", { target: chatName })}
						</DialogTitle>
						<DialogDescription>
							{t(
								endsScheduled
									? "agents.runtime.chatWaitsForScheduledTitle"
									: "agents.runtime.discardSourceDescription",
							)}
						</DialogDescription>
					</DialogHeader>
					{failure && <ErrorText>{failureText(failure)}</ErrorText>}
					<DialogActionFooter
						onCancel={() => {
							setConfirmDiscard(false);
							setFailure(null);
						}}
						confirmLabel={t("agents.runtime.discardSourceAction")}
						busyLabel={t("agents.runtime.discardSourceBusy")}
						busy={switching}
						variant="destructive"
						onConfirm={() =>
							run(
								() => port.applyChatNow(),
								() => setConfirmDiscard(false),
							)
						}
					/>
				</DialogContent>
			</Dialog>
		</>
	);
}
