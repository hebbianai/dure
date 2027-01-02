import { MessageCircleQuestion, Paperclip, Pin, Play, RotateCw, TriangleAlert } from "lucide-react";
import { memo, useCallback, useSyncExternalStore } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { goesOnElsewhereRowText } from "@/components/team/AgentContinuesLine";
import {
	stopWords,
	useAgentMarkedState,
	useAppAgentNow,
	useRestingText,
	useUnlistedChatActivity,
	useResponseTiming,
} from "@/components/team/useAgentNow";
import { Titled } from "@/components/ui/tooltip";
import { useScheduleNotice } from "@/lib/work/scheduleNotice";
import { Button } from "@/components/ui/button";
import { RowMenuButton } from "@/components/ui/icon-button";
import { useOpenBesideRow } from "@/components/work/useOpenBesideRow";
import { useWorkRowAccount } from "@/components/work/useWorkRowAccount";
import { type WorkRow, useRowName } from "@/components/work/useWorkConversations";
import { useWorkResume, workFirstStart } from "@/components/work/useWorkResume";
import { useUnreachableComputer } from "@/components/work/WorkConversationWait";
import { WorkRowHoverCard } from "@/components/work/WorkRowHoverCard";
import { WorkRowMenu, type WorkRowPinMove } from "@/components/work/WorkRowMenu";
import { UnfinishedText } from "@/components/work/WorkUnfinishedBar";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentUnfinishedItem, useUnstaffedClaims } from "@/lib/agents/agentUnfinishedStore";
import { structuredActivityDisplayState } from "@/lib/agents/structuredAgentRuntime";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { DELIVERY_UNCONFIRMED_CODE } from "@/lib/agents/chat/unconfirmedDelivery";
import { exitedOnItsOwn, type NeedsPerson } from "@/lib/agents/needsPerson";
import { currentLang, subscribeLang, t } from "@/lib/i18n";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import {
	liveDirectAgentId,
	newestIsReaders,
	readerMessageUnanswered,
	readerMessageUnconfirmed,
	readerMessageWaits,
	waitsForPerson,
} from "@/lib/team/recentConversations";
import { dayLabel } from "@/lib/team/teamTime";
import { openContextMenuFromElement } from "@/lib/ui/keyboardContextMenu";
import { clockTime, daysBefore } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";
import { unlistedChatAgentNow } from "@/lib/work/agentNow";
import { rowMarkState, rowQuestions, workRowProvider } from "@/lib/work/conversationList";
import { questionCountLabel } from "@/lib/work/openQuestions";
import type { RowAccount as RowAccountNamed } from "@/lib/work/rowAccount";
import { rowAgentNow } from "@/lib/work/rowAgentNow";
import { useFailedStart, useFailedStarts, useStartWaits } from "@/lib/work/failedStartStore";
import {
	claimNotice,
	rowNowAllowsUnfinished,
	unfinishedRowLine,
} from "@/lib/work/unfinishedNotice";
import type { WorkListChoices } from "@/lib/work/workSections";
import { subscribeSettledWork, turnWasStopped } from "@/lib/work/workTurnReads";

/** The newest words, "You: …" when they are the person's own. */
function rowWords(row: WorkRow): string | undefined {
	if (!row.direct) return undefined;
	const { newest } = row.direct;
	return newestIsReaders(row.direct)
		? t("work.conversations.yours", { text: newest.text })
		: newest.text;
}

/** What an ended or unreachable agent's row says, by whether the person's
 * message waits. */
const AWAY_WORDS = {
	notRunning: [
		"work.conversations.notRunning",
		"work.conversations.notRunningMessageWaits",
	],
	exitedUnexpectedly: [
		"agents.row.unexpectedExit",
		"work.conversations.unexpectedExitMessageWaits",
	],
	unreached: [
		"work.conversations.unreachable",
		"work.conversations.unreachableMessageWaits",
	],
	unreachedServer: [
		"work.conversations.unreachableServer",
		"work.conversations.unreachableServerMessageWaits",
	],
} as const;

/** What the row says of its agent, from what the line under its conversation
 * says of it (`useAppAgentNow`) as `rowAgentNow` picks it, with whether
 * Settings → Backends says its backend reaches nothing and whether its
 * provider exited on its own (`useNeedsPerson`): `words` in place of
 * the newest words (a working one's time in whole minutes), or `state` for
 * the row's accessible name alone. `stopped`: the words say why it
 * stopped, so a compact row, which shows none, says them there too.
 * `mark`: what its mark shows in place of its own session's activity. */
function useAgentWords(
	row: WorkRow,
	markedUnread: boolean,
	need: NeedsPerson | undefined,
	unlisted: DureAgentActivityV1 | undefined,
	backend: string | undefined,
): {
	words?: string;
	state?: string;
	unreachable?: string;
	resumable?: true;
	mark?: "waiting" | "working" | "error" | "limit";
	stopped?: true;
	timedWait?: true;
	warning?: string;
	/** Row is quiet/ended/resting with no active work, failure, or wait, so an
	 * unfinished-work summary can take the secondary line (#4859). */
	quietForUnfinished?: true;
} {
	// A message of which nobody knows whether it arrived waits for nothing:
	// its row says that instead (`unconfirmed` below), and its agent's state
	// is then for the row's accessible name alone.
	const unconfirmed = row.direct !== undefined && readerMessageUnconfirmed(row.direct);
	const messageWaits = row.direct !== undefined && readerMessageWaits(row.direct) && !unconfirmed;
	const unanswered = row.direct !== undefined && readerMessageUnanswered(row.direct);
	const wordsWait =
		markedUnread || !!row.teammateQuestions || (row.direct !== undefined && waitsForPerson(row.direct));
	const { unreachable, server } = useUnreachableComputer(row.agent?.profile);
	const askedAtMs = unanswered ? row.direct?.newest.atMs : undefined;
	const current =
		useAppAgentNow(row.agent?.id, askedAtMs, backend) ??
		(unlisted ? unlistedChatAgentNow(unlisted, askedAtMs) : null);
	// Before the first observation the display fallback is "exited". An
	// unreachable backend has not confirmed that its agent stopped.
	const now = rowAgentNow(
		unreachable && row.agent?.session === "unreached" ? { kind: "away", display: "unknown" } : current,
		{
			words: row.direct !== undefined,
			messageWaits,
			unanswered,
			wordsWait,
			asks: rowQuestions(row) > 0,
			unreachable,
			exitedAlone: row.agent !== undefined && exitedOnItsOwn(need),
		},
	);
	const goesOnWith = useAgentAttention((state) => (row.agent ? state.recoveryResumesOn[row.agent.id] : undefined));
	const turnStopped = useSyncExternalStore(subscribeSettledWork, () => turnWasStopped(row.key));
	const displayState = useAgentAttention((state) =>
		row.agent ? state.displayStates[row.agent.id] : undefined,
	);
	const quietForUnfinished = rowNowAllowsUnfinished(now, {
		displayState: row.agent ? displayState : undefined,
		session: row.agent?.session,
		awaitingFirstStart: Boolean(row.agent && workFirstStart(row.agent.app)),
	})
		? (true as const)
		: undefined;
	const { time, wait, warning } = useResponseTiming(now?.kind === "responding" ? now : undefined);
	const resting = useRestingText(
		now && "messageWaits" in now ? now.restingSinceMs : undefined,
	);
	if (!now) {
		if (row.agent?.session === "unreached" && workFirstStart(row.agent.app))
			return { resumable: true };
		return turnStopped
			? {
					words: t("work.conversations.stopped"),
					stopped: true,
					...(quietForUnfinished ? { quietForUnfinished } : {}),
				}
			: quietForUnfinished
				? { quietForUnfinished }
				: {};
	}
	// The row has one time, its newest message's.
	if (now.kind === "stopped") {
		// The turn that ended is the unconfirmed message's own: `unconfirmed` is
		// all there is to say of it, and nothing failed for certain (#4817).
		if (unconfirmed && now.cause?.error === DELIVERY_UNCONFIRMED_CODE) return { stopped: true, mark: "waiting" };
		const { row: short, text, atLimit } = stopWords(now, undefined, now.atLimit);
		return { words: short ?? text, stopped: true, mark: atLimit && "limit" };
	}
	if (now.kind === "continues")
		return {
			words:
				goesOnWith && !now.fault
					? goesOnElsewhereRowText(goesOnWith, now.atMs)
					: agentRecoveryText({ continuesAtMs: now.atMs, fault: now.fault }),
			stopped: true,
		};
	if (now.kind !== "responding") {
		// Only a row that stays although its agent is done is known as stopped.
		if (turnStopped && !now.restsAfterFailure) return {
			words: t("work.conversations.stopped"),
			stopped: true,
			...(quietForUnfinished ? { quietForUnfinished } : {}),
			...(resting ? { state: resting, mark: "waiting" as const } : {}),
			...(now.kind === "unreached" ? {} : { resumable: true as const }),
		};
		const kind = now.kind === "unreached" && server ? "unreachedServer" : now.kind;
		const said = now.restsAfterFailure
			? stopWords({}, undefined, now.restsAfterFailure === "limit").text
			: !resting
				? t(AWAY_WORDS[kind][now.messageWaits ? 1 : 0], server ? { server } : undefined)
				: now.messageWaits
					? t("work.conversations.restingMessageWaits")
					: resting;
		return {
			...(now.inPlace && !unconfirmed ? { words: said } : { state: said }),
			...(now.kind === "unreached" ? { unreachable: said } : { resumable: true as const }),
			...(quietForUnfinished ? { quietForUnfinished } : {}),
			mark: !resting
				? undefined
				: now.restsAfterFailure === "limit"
					? "limit"
					: now.restsAfterFailure
						? "error"
						: "waiting",
			...(now.restsAfterFailure ? { stopped: true as const } : {}),
		};
	}
	if (now.switchingAccount) return { words: agentRecoveryText({ switchingAccount: true }) };
	if (wait) return { words: wait, mark: "working", timedWait: true, warning };
	const word = t(
		now.compactingSinceMs !== undefined ? "common.compacting" : now.unconfirmed
			? "agents.progress.unconfirmed"
			: AGENT_STATUS_MARK[now.display].labelKey,
	);
	return { words: time ? `${word} · ${time}` : word, mark: now.compactingSinceMs !== undefined ? "working" : undefined };
}

/** Today's time, else the day. */
export function rowTime(atMs: number, nowMs: number): string {
	return daysBefore(atMs, nowMs) === 0 ? clockTime(atMs) : dayLabel(atMs, nowMs);
}

interface WorkConversationRowProps {
	readonly row: WorkRow;
	readonly menu: {
		names: readonly string[];
		choices: WorkListChoices;
		shortId(id: string): string;
	};
	/** It stands under its lead, the row before it. */
	readonly under: boolean;
	/** Indented beneath a folder, connection, or section heading. */
	readonly indented?: boolean;
	/** Single-line compact row without the message preview line. */
	readonly compact?: boolean;
	/** A pinned one shows its pin: not under the heading that says so. */
	readonly pinMark: boolean;
	/** Reorder controls while the row stands in the Pinned group. */
	readonly pinMove?: WorkRowPinMove;
	readonly markedUnread: boolean;
	readonly selected: boolean;
	/** Local calendar day token so memoized rows update after midnight. */
	readonly day?: number;
	/** UI language token so memoized rows update on language switch. */
	readonly lang?: string;
	onSelect?(): void;
	onSelectRow?(row: WorkRow): void;
}

/** Single conversation row in the Work sidebar list. Supports both full preview
 * rows and compact single-line density while preserving hover cards, menus,
 * drag-to-open-beside, and Resume actions. */
export const MemoWorkConversationRow = memo(function WorkConversationRowContent({
	row,
	menu,
	under,
	indented = false,
	compact = false,
	pinMark,
	pinMove,
	markedUnread,
	selected,
	need,
	day,
	lang,
	onSelect,
	onSelectRow,
}: WorkConversationRowProps & { readonly need: NeedsPerson | undefined }) {
	// Keep day and lang consumed in render; React.memo compares them as props so
	// timestamps ("Yesterday") and localized copy update without unmemoizing.
	void day;
	void lang;
	const name = useRowName(row);
	const notice = useScheduleNotice(row.agent?.app, name);
	const handleSelect = useCallback(() => {
		if (onSelectRow) onSelectRow(row);
		else onSelect?.();
	}, [onSelectRow, onSelect, row]);
	const opens = useOpenBesideRow(row, handleSelect);
	const unlistedAgentId =
		row.agent || !row.direct ? undefined : liveDirectAgentId(row.direct);
	const unlisted = useUnlistedChatActivity(
		unlistedAgentId ? row.direct?.source.profile : undefined,
		unlistedAgentId,
	);
	const session =
		useAgentMarkedState(row.agent?.id) ??
		(unlisted && structuredActivityDisplayState(unlisted));
	// Its request is still its lead's to answer: the row stays where it is.
	const waitsForLead = useAgentAttention((state) =>
		row.agent !== undefined && state.waitsForLead[row.agent.id] === true,
	);
	const account = useWorkRowAccount(row, session, need?.signIn === true);
	const backend = row.agent ? agentManagerBackendProfileId(row.agent.app) : row.direct?.source.profile;
	const said = useAgentWords(row, markedUnread, need, unlisted, backend);
	const agentId = row.agent?.id ?? unlistedAgentId;
	const unfinished = useAgentUnfinishedItem(backend, agentId);
	const claims = useUnstaffedClaims(backend, agentId);
	const failedStart = useFailedStart(row);
	const folderWaits = useStartWaits(row);
	const retrying = useFailedStarts((state) => state.busy.has(row.key));
	// A failed child is listed only while it needs a sign-in.
	const startWords = row.child
		? "agents.row.signInExit"
		: failedStart?.folderDeclined
			? "agents.startFailure.folderNotTrusted"
			: row.startWaits
				? "work.conversations.notStartedMessageWaits"
				: "work.conversations.notStarted";
	// Nobody knows whether its agent has a message of the person's (#4301):
	// the row says so in place of its agent's state, and waits for them
	// unless the agent is stopped (`unconfirmedWaits`).
	const unconfirmed =
		!failedStart &&
		!folderWaits &&
		row.direct !== undefined &&
		readerMessageUnconfirmed(row.direct)
			? t("work.conversations.deliveryUnconfirmed")
			: undefined;
	const questions = rowQuestions(row);
	const questionWords = questions > 0 && !failedStart && !folderWaits && !unconfirmed
		? questionCountLabel(questions) : undefined;
	const unfinishedWords =
		!failedStart &&
		!folderWaits &&
		!unconfirmed &&
		!questionWords &&
		!(waitsForLead && !row.waits) &&
		!row.waits &&
		!markedUnread &&
		said.quietForUnfinished
			? (unfinished ? unfinishedRowLine(unfinished) : claimNotice(claims)?.text)
			: undefined;
	const words = failedStart
		? t(startWords)
		: folderWaits
			? t("work.conversations.folderWaits")
			: (unconfirmed ?? questionWords ??
				(waitsForLead && !row.waits
					? t("work.conversations.waitsForLead")
					: (unfinishedWords ?? said.words ?? rowWords(row))));
	// The same action and words in the time's place and first in the menu.
	const app = said.resumable ? row.agent?.app : undefined;
	const { resume, resuming, label: resumeLabel } = useWorkResume(app);
	const profile = row.direct?.source.profile;
	const retry =
		failedStart && !failedStart.onlyRemove && profile !== undefined
			? () => void useFailedStarts.getState().retry(row.key, profile)
			: undefined;
	const goOn = resume ?? retry;
	const files = row.direct?.newest.files ?? 0;
	const unread = Math.max(row.direct?.unread ?? 0, markedUnread ? 1 : 0);
	const waits = row.waits || markedUnread;
	const warning = words === said.words ? said.warning : undefined;
	const paddingLeft = indented
		? under
			? "pl-8"
			: "pl-5"
		: under
			? "pl-6"
			: "pl-2";

	return (
		<WorkRowMenu
			row={row}
			{...menu}
			pinMove={pinMove}
			resume={resume && { run: resume, label: resumeLabel }}
		>
			<WorkRowHoverCard row={row} name={name} unreachable={said.unreachable}>
				<div className="group/work-row relative">
					<button
						type="button"
						aria-current={selected || undefined}
						data-under={under || undefined}
						data-compact={compact || undefined}
						className={cn(
							"flex w-full min-w-0 gap-2 rounded-md pr-2 text-left transition-colors duration-150 outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring",
							compact ? "items-center py-1" : "items-start py-1.5",
							paddingLeft,
							selected
								? "bg-glass-tint-selected text-foreground"
								: "group-hover/work-row:bg-glass-tint-hover",
						)}
						{...opens}
					>
						{/* An agent this app doesn't list shows the provider its backend
						    names, if it names one, and the same dot while it waits. */}
						<AgentActivityGlyph
							agent
							size={14}
							provider={workRowProvider(row)}
							activity={rowMarkState(waits, failedStart ? "exited" : said.mark ?? (waitsForLead ? "waiting" : session))}
							className="h-4 items-center"
						/>
						<span className="flex min-w-0 flex-1 flex-col gap-0.5">
							<span
								className={cn(
									"flex min-w-0 items-center gap-1.5",
									goOn && row.atMs === undefined &&
										"group-hover/work-row:pr-12 group-focus-within/work-row:pr-12 group-data-[state=open]/work-row-menu:pr-12",
									goOn && row.atMs !== undefined &&
										"group-hover/work-row:pr-5 group-focus-within/work-row:pr-5 group-data-[state=open]/work-row-menu:pr-5",
									!goOn && row.atMs === undefined &&
										"group-hover/work-row:pr-6 group-focus-within/work-row:pr-6 group-data-[state=open]/work-row-menu:pr-6",
								)}
							>
								{/* Beside an account the name keeps its own width, and
								    the account takes what is left (#3901). */}
								<span
									data-slot="work-row-name"
									className={cn(
										"min-w-0 truncate text-xs",
										!account && "flex-1",
										waits || selected
											? "font-medium text-foreground"
											: "text-foreground/90",
									)}
								>
									{name}
								</span>
								{account && <RowAccount account={account} />}
								{said.state && !unfinishedWords && <span className="sr-only">, {said.state}</span>}
								{((compact && (said.stopped || said.unreachable || said.timedWait)) || unconfirmed) && said.words && !unfinishedWords && <span className="sr-only">, {said.words}</span>}
								{compact && unfinishedWords && <span className="sr-only">, {unfinishedWords}</span>}
								{compact && waitsForLead && <span className="sr-only">, {t("work.conversations.waitsForLead")}</span>}
								{compact && unconfirmed && <span className="sr-only">, {unconfirmed}</span>}
								{pinMark && row.agent?.pinned !== undefined && (
									<Pin
										aria-label={t("spaces.pane.pinned")}
										className="size-3 shrink-0 text-muted-foreground"
									/>
								)}
								{notice && (
									<Titled title={notice.message}>
										<TriangleAlert role="img" aria-label={notice.message} className="size-3 shrink-0 text-status-warn" />
									</Titled>
								)}
								{row.direct?.notSent && (
									<TriangleAlert
										aria-label={t("work.conversations.notSent")}
										className="size-3 shrink-0 text-status-error"
									/>
								)}
								{files > 0 && (
									<Paperclip
										aria-label={t("work.conversations.files", { count: files })}
										className="size-3 shrink-0 text-muted-foreground"
									/>
								)}
								{compact && (questionWords ? (
									<>
										<MessageCircleQuestion aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
										<span className="sr-only">{questionWords}</span>
									</>
								) : unread > 0 && <UnreadMark count={unread} />)}
								{row.atMs !== undefined && (
									<time
										className="shrink-0 text-meta text-muted-foreground tabular-nums transition-opacity group-focus-within/work-row:opacity-0 group-hover/work-row:opacity-0 group-data-[state=open]/work-row-menu:opacity-0"
									>
										{rowTime(row.atMs, Date.now())}
									</time>
								)}
							</span>
							{!compact && (words || unread > 0) && (
								<span className="flex min-w-0 items-start gap-2">
									<span
										title={warning}
										className={cn(
											"min-w-0 flex-1 text-meta",
											unfinishedWords ? "break-words" : "[overflow-wrap:anywhere]",
											warning ? "text-status-warn" : waits ? "text-foreground/90" : "text-muted-foreground",
											// State lines wrap whole
											// (even onto a third line) and is never cut (#4859).
											// Why it stopped or didn't start, that delivery was not
											// confirmed, and a timed wait are read on up
											// to two lines.
											unfinishedWords || questionWords
												? undefined
												: waits || said.stopped || failedStart?.folderDeclined || unconfirmed || said.timedWait
													? "line-clamp-2"
													: "truncate",
											said.timedWait && "tabular-nums",
										)}
									>
										{unfinishedWords ? (
											<UnfinishedText
												text={unfinishedWords}
												branch={unfinished?.worktree?.branch}
											/>
										) : (
											words
										)}
									</span>
									{unread > 0 && <UnreadMark count={unread} />}
								</span>
							)}
						</span>
					</button>
					<div
						className={cn(
							"pointer-events-none absolute right-1 flex items-center gap-0.5 opacity-0 transition-opacity group-focus-within/work-row:pointer-events-auto group-focus-within/work-row:opacity-100 group-hover/work-row:pointer-events-auto group-hover/work-row:opacity-100 group-data-[state=open]/work-row-menu:pointer-events-auto group-data-[state=open]/work-row-menu:opacity-100",
							compact ? "top-0.5" : "top-1",
						)}
					>
						{goOn && (
							<Button
								type="button"
								variant="ghost"
								size="icon-xs"
								title={resume ? resumeLabel : t("common.retry")}
								aria-busy={resuming || retrying || undefined}
								className="size-[22px] text-muted-foreground"
								onClick={goOn}
							>
								{resume ? <Play className="fill-current" /> : <RotateCw />}
							</Button>
						)}
						<RowMenuButton
							title={t("work.row.actions")}
							aria-haspopup="menu"
							className="text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground group-data-[state=open]/work-row-menu:bg-glass-tint-selected group-data-[state=open]/work-row-menu:text-foreground"
							onClick={(event) => {
								event.stopPropagation();
								openContextMenuFromElement(event.currentTarget);
							}}
						/>
					</div>
				</div>
			</WorkRowHoverCard>
		</WorkRowMenu>
	);
});

export function WorkConversationRow(props: WorkConversationRowProps) {
	const need = useNeedsPerson().get(props.row.agent?.id ?? "");
	const day = useLocalDayTick();
	const lang = useSyncExternalStore(subscribeLang, currentLang, currentLang);
	return (
		<MemoWorkConversationRow
			{...props}
			need={need}
			day={props.day ?? day}
			lang={props.lang ?? lang}
		/>
	);
}

/** The account a row names (#3901), in the accent of what waits for the
 * person only when they must act on it. Its box has no width of its own and
 * cancels the gap before it, so the name is laid out as if no account were
 * there: the account gets only the room the name leaves, is cut first, and
 * shows nothing in less room than a few letters take. A screen reader hears
 * it either way. */
function RowAccount({ account }: { account: RowAccountNamed }) {
	return (
		<>
			<span
				data-slot="work-row-account"
				className="@container -ml-1.5 flex min-w-0 flex-1 justify-end"
			>
				<Titled title={account.why}>
					<span
						aria-hidden="true"
						data-acts={account.acts || undefined}
						className={cn(
							"hidden min-w-0 truncate pl-1.5 text-meta @min-[3rem]:block",
							account.acts ? "text-status-warn" : "text-muted-foreground",
						)}
					>
						{account.text}
					</span>
				</Titled>
			</span>
			<span className="sr-only">, {account.why}</span>
		</>
	);
}

/** How many words the person has not read yet, under the row's time in the
 * accent of the timeline's "New" line, from two up (#2970). One unread has no
 * second sign: the dot on the row's mark says it already. A screen reader
 * hears the number with "unread" either way. */
function UnreadMark({ count }: { count: number }) {
	const said = (
		<span className="sr-only">
			, {t("work.conversations.unread", { count })}
		</span>
	);
	if (count < 2) return said;
	return (
		<span className="flex h-4 shrink-0 items-center">
			<span
				aria-hidden="true"
				className="min-w-4 rounded-full bg-status-warn px-1 text-center text-[10px] leading-4 font-medium text-background tabular-nums"
			>
				{count > 99 ? "99+" : count}
			</span>
			{said}
		</span>
	);
}
