import { ChevronRight, Paperclip, Pin, TriangleAlert } from "lucide-react";
import { useMemo, useState } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { WorkListHead } from "@/components/work/WorkListHead";
import { WorkNewRow } from "@/components/work/WorkNewRow";
import { WorkRowMenu } from "@/components/work/WorkRowMenu";
import { WorkStarts } from "@/components/work/WorkStarts";
import { type WorkRow, useRowName, useWorkConversations } from "@/components/work/useWorkConversations";
import { useWorkFound } from "@/components/work/useWorkFound";
import { useWorkStarts } from "@/components/work/useWorkStarts";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { dayLabel } from "@/lib/team/teamTime";
import { clockTime, daysBefore } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";
import { rowMarkState } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { workShortIds } from "@/lib/work/workIdentity";
import { clearWorkReminder } from "@/lib/work/workListActions";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { rowChoices } from "@/lib/work/workSections";

/** The new Work screen's list (#2651): one row for each agent the person
 * works with, including pinned conversations. While they search, every agent
 * and conversation that matches, with nothing folded away. */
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
	const rows = found ?? (all ? list.rows : list.rows.slice(0, list.shown));
	const hasHidden = !found && list.hidden.length > 0;
	const renderRow = (row: WorkRow) => {
		const heading = !found ? list.headings.get(row.key) : undefined;
		return (
			<li key={row.key}>
				{heading !== undefined && (
					<h3 className="truncate px-2 pt-3 pb-1 text-meta font-medium text-muted-foreground" title={heading ?? undefined}>
						{heading ?? t("work.row.ungrouped")}
					</h3>
				)}
				<WorkRowMenu row={row} names={list.names} choices={list.choices} shortId={shortId}>
					<WorkConversationRow
						row={row}
						markedUnread={rowChoices(row, list.choices).markedUnread}
						selected={!newOpen && row.key === list.selected?.key}
						onSelect={() => {
							useWorkNewStore.getState().close();
							clearWorkReminder(row);
							select(row.key);
						}}
					/>
				</WorkRowMenu>
			</li>
		);
	};
	return (
		<div data-slot="work-conversations" className={cn("flex min-h-0 min-w-0 flex-col", className)}>
			<WorkListHead />
			<WorkNewRow />
			{!found && <WorkStarts starts={starts} />}
			{rows.length === 0 && !hasHidden ? (
				starts.length === 0 || found ? (
					<p className="px-3 py-2 text-meta text-muted-foreground">
						{t(found ? "work.conversations.noMatches" : "work.list.empty")}
					</p>
				) : null
			) : (
				<SidebarScrollArea edgeFade className="min-h-0 flex-1" viewportClassName="pb-3">
					<ul className="flex flex-col gap-px px-1.5">
						{rows.map(renderRow)}
					</ul>
					{!found && !all && list.shown < list.rows.length && (
						<button
							type="button"
							className="mx-1.5 mt-1 rounded-md px-2 py-1 text-left text-meta text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground"
							onClick={showAll}
						>
							{t("work.conversations.showAll", { count: list.rows.length })}
						</button>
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
							{showHidden && <ul className="flex flex-col gap-px px-1.5">{list.hidden.map(renderRow)}</ul>}
						</>
					)}
				</SidebarScrollArea>
			)}
		</div>
	);
}

/** The newest words, "You: …" when they are the person's own. */
function rowWords(row: WorkRow): string | undefined {
	const newest = row.direct?.newest;
	if (!newest) return undefined;
	const mine = row.direct?.with.some((each) => each.kind === "person" && each.principal === newest.author);
	return mine ? t("work.conversations.yours", { text: newest.text }) : newest.text;
}

/** Today's time, else the day. */
function rowTime(atMs: number, nowMs: number): string {
	return daysBefore(atMs, nowMs) === 0 ? clockTime(atMs) : dayLabel(atMs, nowMs);
}

function WorkConversationRow({
	row,
	markedUnread,
	selected,
	onSelect,
}: {
	row: WorkRow;
	markedUnread: boolean;
	selected: boolean;
	onSelect(): void;
}) {
	const name = useRowName(row);
	const session = useAgentAttention((state) => (row.agent ? state.displayStates[row.agent.id] : undefined));
	const words = rowWords(row);
	const files = row.direct?.newest.files ?? 0;
	const unread = Math.max(row.direct?.unread ?? 0, markedUnread ? 1 : 0);
	const waits = row.waits || markedUnread;
	return (
		<button
			type="button"
			aria-current={selected || undefined}
			className={cn(
				"flex w-full min-w-0 items-start gap-2 rounded-md px-2 py-1.5 text-left",
				selected ? "bg-glass-tint-selected" : "hover:bg-glass-tint-hover",
			)}
			onClick={onSelect}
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
					{row.agent?.pinned && (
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
						<time className="shrink-0 text-meta text-muted-foreground tabular-nums">
							{rowTime(row.atMs, Date.now())}
						</time>
					)}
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
