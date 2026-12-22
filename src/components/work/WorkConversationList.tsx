import { ChevronRight, Paperclip, Pin, Play, TriangleAlert } from "lucide-react";
import { useMemo, useState } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { WorkListGroup } from "@/components/work/WorkListGroup";
import { WorkListHead } from "@/components/work/WorkListHead";
import { WorkRowHoverCard } from "@/components/work/WorkRowHoverCard";
import { WorkRowMenu } from "@/components/work/WorkRowMenu";
import { WorkStarts } from "@/components/work/WorkStarts";
import { useOpenBesideRow } from "@/components/work/useOpenBesideRow";
import { useWorkResume } from "@/components/work/useWorkResume";
import { type WorkRow, useRowName, useWorkConversations } from "@/components/work/useWorkConversations";
import { useAppAgentNow, useWorkedFor } from "@/components/team/useAgentNow";
import { useWorkFound } from "@/components/work/useWorkFound";
import { useWorkStarts } from "@/components/work/useWorkStarts";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { saidUnreachable } from "@/lib/platform/backendStatus";
import { newestIsReaders, waitsForPerson } from "@/lib/team/recentConversations";
import { dayLabel } from "@/lib/team/teamTime";
import { showErrorToast } from "@/lib/toast";
import { clockTime, daysBefore } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";
import { rowAgentNow } from "@/lib/work/rowAgentNow";
import { rowMarkState } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { workShortIds } from "@/lib/work/workIdentity";
import { changeWorkRow, clearWorkReminder } from "@/lib/work/workListActions";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { groupDropChange, rowChoices, type WorkGroup, type WorkListChoices } from "@/lib/work/workSections";

/** The new Work screen's list (#2651): one row for each agent the person
 * works with, what waits for them first, the rest in groups: the person's
 * sections, then each project. While they search, every agent and
 * conversation that matches, with nothing folded away. */
export function WorkConversationList({ className }: { className?: string }) {
	const list = useWorkConversations();
	const newOpen = useWorkNewStore((state) => state.open);
	const all = useWorkConversationStore((state) => state.all);
	const showAll = useWorkConversationStore((state) => state.showAll);
	const select = useWorkConversationStore((state) => state.select);
	// Times say "Yesterday" from midnight on.
	useLocalDayTick();
	const starts = useWorkStarts();
	const found = useWorkFound(list);
	const [showHidden, setShowHidden] = useState(false);
	const shortId = useMemo(() => workShortIds(list.every), [list.every]);
	const rows = found ?? list.rows;
	const hasHidden = !found && list.hidden.length > 0;
	// One project and no section of the person's is a plain list.
	const headed = list.groups.length > 1 || list.groups.some((group) => group.section);
	// A row dropped on a group: into a section, or out of one on its own
	// project's group.
	const dropOn = (group: WorkGroup<WorkRow>) => (key: string) => {
		const row = list.every.find((each) => each.key === key);
		const change = row && groupDropChange(row, list.choices, group, list.projectOf);
		return row && change
			? () => void changeWorkRow(row, change).catch(() => showErrorToast(t("work.row.saveFailed")))
			: undefined;
	};
	// `headedPinned`: it stands under the heading that says it is pinned.
	const renderRow = (row: WorkRow, under = false, headedPinned = false) => {
		return (
			<li key={row.key}>
				<WorkConversationRow
					row={row}
					menu={{ names: list.names, choices: list.choices, shortId }}
					under={under}
					pinMark={!headedPinned}
					markedUnread={rowChoices(row, list.choices).markedUnread}
					selected={!newOpen && row.key === list.selected?.key}
					onSelect={() => {
						useWorkNewStore.getState().close();
						clearWorkReminder(row);
						select(row.key);
					}}
				/>
			</li>
		);
	};
	return (
		<div data-slot="work-conversations" className={cn("flex min-h-0 min-w-0 flex-col", className)}>
			<WorkListHead />
			{!found && <WorkStarts starts={starts} />}
			{rows.length === 0 && !hasHidden ? (
				starts.length === 0 || found ? (
					<p className="px-3 py-2 text-meta text-muted-foreground">
						{t(found ? "work.conversations.noMatches" : "work.list.empty")}
					</p>
				) : null
			) : (
				<SidebarScrollArea edgeFade className="min-h-0 flex-1" viewportClassName="pt-1.5 pb-3">
					{found ? (
						<ul className="flex flex-col gap-px px-1.5">{found.map((row) => renderRow(row))}</ul>
					) : (
						<>
							{list.urgent.length > 0 && (
								<ul className="flex flex-col gap-px px-1.5">{list.urgent.map((row) => renderRow(row))}</ul>
							)}
							{list.groups.map((group) => (
								<WorkListGroup
									key={group.key}
									group={group}
									headed={headed}
									folded={headed && list.choices.folded[group.key] !== undefined}
									all={all}
									showAll={showAll}
									renderRow={(row, under) => renderRow(row, under, headed && group.pinned === true)}
									dropOf={dropOn(group)}
								/>
							))}
						</>
					)}
					{hasHidden && (
						<>
							<button
								type="button"
								aria-expanded={showHidden}
								className="mx-1.5 mt-1 flex items-center gap-1 rounded-md px-2 py-1 text-meta text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground"
								onClick={() => setShowHidden(!showHidden)}
							>
								<ChevronRight aria-hidden className={cn("size-3", showHidden && "rotate-90")} />
								{t("work.row.hidden", { count: list.hidden.length })}
							</button>
							{showHidden && <ul className="flex flex-col gap-px px-1.5">{list.hidden.map((row) => renderRow(row))}</ul>}
						</>
					)}
				</SidebarScrollArea>
			)}
		</div>
	);
}

/** The newest words are the person's own. */
function newestIsMine(row: WorkRow): boolean {
	return row.direct !== undefined && newestIsReaders(row.direct);
}

/** The newest words, "You: …" when they are the person's own. */
function rowWords(row: WorkRow): string | undefined {
	const newest = row.direct?.newest;
	if (!newest) return undefined;
	return newestIsMine(row) ? t("work.conversations.yours", { text: newest.text }) : newest.text;
}

/** What an ended or unreachable agent's row says, by whether the person's
 * message waits. */
const AWAY_WORDS = {
	notRunning: ["work.conversations.notRunning", "work.conversations.notRunningMessageWaits"],
	exitedUnexpectedly: ["agents.row.unexpectedExit", "work.conversations.unexpectedExitMessageWaits"],
	unreached: ["work.conversations.unreachable", "work.conversations.unreachableMessageWaits"],
} as const;

/** What the row says of its agent, from what the line under its conversation
 * says of it (`useAppAgentNow`) as `rowAgentNow` picks it, with whether
 * Settings → Backends says its backend reaches nothing and whether its
 * provider exited on its own (`useNeedsPerson`): `words` in place of
 * the newest words (a working one's time in whole minutes), or `state` for
 * the row's accessible name alone. */
function useAgentWords(row: WorkRow, markedUnread: boolean): { words?: string; state?: string; ended?: true } {
	const mine = newestIsMine(row);
	const wordsWait = markedUnread || (row.direct !== undefined && waitsForPerson(row.direct));
	const unreachable = useBackendCompatibilityStore(saidUnreachable(row.agent?.profile));
	const needs = useNeedsPerson();
	const now = rowAgentNow(useAppAgentNow(row.agent?.id, mine ? row.direct?.newest.atMs : undefined), {
		words: row.direct !== undefined,
		mine,
		wordsWait,
		unreachable,
		exitedAlone: row.agent !== undefined && exitedOnItsOwn(needs.get(row.agent.id)),
	});
	const time = useWorkedFor(now?.kind === "responding" ? now.sinceMs : undefined);
	if (!now) return {};
	if (now.kind !== "responding") {
		const said = t(AWAY_WORDS[now.kind][now.messageWaits ? 1 : 0]);
		const ended = now.kind === "unreached" ? {} : { ended: true as const };
		return { ...(now.inPlace ? { words: said } : { state: said }), ...ended };
	}
	const word = t(now.unconfirmed ? "agents.progress.unconfirmed" : AGENT_STATUS_MARK[now.display].labelKey);
	return { words: time ? `${word} · ${time}` : word };
}

/** Today's time, else the day. */
function rowTime(atMs: number, nowMs: number): string {
	return daysBefore(atMs, nowMs) === 0 ? clockTime(atMs) : dayLabel(atMs, nowMs);
}

function WorkConversationRow({
	row,
	menu,
	under,
	pinMark,
	markedUnread,
	selected,
	onSelect,
}: {
	row: WorkRow;
	menu: { names: readonly string[]; choices: WorkListChoices; shortId(id: string): string };
	/** It stands under its lead, the row before it. */
	under: boolean;
	/** A pinned one shows its pin: not under the heading that says so. */
	pinMark: boolean;
	markedUnread: boolean;
	selected: boolean;
	onSelect(): void;
}) {
	const name = useRowName(row);
	const opens = useOpenBesideRow(row, onSelect);
	const session = useAgentAttention((state) => (row.agent ? state.displayStates[row.agent.id] : undefined));
	const said = useAgentWords(row, markedUnread);
	const words = said.words ?? rowWords(row);
	// Resume, in the time's place while the row is pointed at or in focus,
	// and first in its menu.
	const app = said.ended ? row.agent?.app : undefined;
	const { resume, resuming } = useWorkResume(app);
	const files = row.direct?.newest.files ?? 0;
	const unread = Math.max(row.direct?.unread ?? 0, markedUnread ? 1 : 0);
	const waits = row.waits || markedUnread;
	return (
		<WorkRowMenu row={row} {...menu} {...(resume ? { onResume: resume } : {})}>
			<WorkRowHoverCard row={row} name={name}>
				<div className="group/work-row relative">
				<button
					type="button"
					aria-current={selected || undefined}
					data-under={under || undefined}
					className={cn(
						"flex w-full min-w-0 items-start gap-2 rounded-md py-1.5 pr-2 text-left",
						under ? "pl-6" : "pl-2",
						selected ? "bg-glass-tint-selected" : "group-hover/work-row:bg-glass-tint-hover",
					)}
					{...opens}
				>
					{/* An agent this app doesn't list has no provider to show, and
					    the same dot while it waits. */}
					<AgentActivityGlyph
						agent
						size={14}
						provider={row.agent?.app.provider}
						activity={rowMarkState(waits, session)}
						className="h-4 items-center"
					/>
					<span className="flex min-w-0 flex-1 flex-col gap-0.5">
						<span className="flex min-w-0 items-center gap-1.5">
							<span className={cn("min-w-0 flex-1 truncate text-xs", waits ? "font-medium text-foreground" : "text-foreground/90")}>
								{name}
							</span>
							{said.state && <span className="sr-only">, {said.state}</span>}
							{pinMark && row.agent?.pinned !== undefined && (
								<Pin aria-label={t("spaces.pane.pinned")} className="size-3 shrink-0 text-muted-foreground" />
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
							{row.atMs !== undefined && (
								<time
									className={cn(
										"shrink-0 text-meta text-muted-foreground tabular-nums",
										resume && "group-focus-within/work-row:opacity-0 group-hover/work-row:opacity-0",
									)}
								>
									{rowTime(row.atMs, Date.now())}
								</time>
							)}
							{/* Room for Resume where no time stands. */}
							{resume && row.atMs === undefined && <span aria-hidden="true" className="w-3.5 shrink-0" />}
						</span>
						{(words || unread > 0) && (
							<span className="flex min-w-0 items-start gap-2">
								<span
									className={cn(
										"min-w-0 flex-1 text-meta [overflow-wrap:anywhere]",
										waits ? "line-clamp-2 text-foreground/90" : "truncate text-muted-foreground",
									)}
								>
									{words}
								</span>
								{unread > 0 && <UnreadMark count={unread} />}
							</span>
						)}
					</span>
				</button>
				{resume && (
					<Button
						type="button"
						variant="ghost"
						size="icon-xs"
						title={t("common.resumeContinue")}
						aria-busy={resuming || undefined}
						className="invisible absolute top-0.5 right-1 text-muted-foreground group-focus-within/work-row:visible group-hover/work-row:visible"
						onClick={resume}
					>
						<Play className="fill-current" />
					</Button>
				)}
				</div>
			</WorkRowHoverCard>
		</WorkRowMenu>
	);
}

/** How many words the person has not read yet, under the row's time in the
 * accent of the timeline's "New" line, from two up (#2970). One unread has no
 * second sign: the dot on the row's mark says it already. A screen reader
 * hears the number with "unread" either way. */
function UnreadMark({ count }: { count: number }) {
	const said = <span className="sr-only">, {t("work.conversations.unread", { count })}</span>;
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
