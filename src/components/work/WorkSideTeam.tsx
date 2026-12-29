import { Fragment, useState } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { LinkMenu } from "@/components/common/LinkMenu";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { ScrollArea } from "@/components/ui/scroll-area";
import { WholeWords } from "@/components/ui/whole-words";
import { WorkSideTeamEmpty } from "@/components/work/WorkSideTeamEmpty";
import { useWorkSideTeam } from "@/components/work/useWorkSideTeam";
import { listOf, t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { dayLabel } from "@/lib/team/teamTime";
import { clockTime, daysBefore } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import type { TeamJobRow } from "@/lib/work/workSideTeam";
import type { Agent } from "@/types";

function formatJobTime(row: TeamJobRow, nowMs: number): string | undefined {
	if (row.working && !row.waits) return t("work.side.team.now");
	if (row.atMs === undefined) return undefined;
	return daysBefore(row.atMs, nowMs) === 0
		? clockTime(row.atMs)
		: dayLabel(row.atMs, nowMs);
}

function pullRequestLabel(
	pr: TeamJobRow["pullRequests"][number],
): string {
	if (pr.state === "merged") {
		return t("work.side.team.prMerged", { number: pr.number });
	}
	if (pr.state === "closed") {
		return t("work.side.team.prClosed", { number: pr.number });
	}
	return t(pr.checksFailed ? "work.side.team.prChecksFailed" : "work.side.team.pr", { number: pr.number });
}

function ReviewLine({ review }: { review: NonNullable<TeamJobRow["pullRequests"][number]["review"]> }) {
	const { state, reader, head, reason, answeredBy } = review;
	const person = answeredBy === "person";
	const words = state === "not-yet"
		? t(person ? "work.side.team.personNotYet" : "work.side.team.reviewNotYet", { reader, reason })
		: t(state === "waiting" ? "work.side.team.reviewWaiting" : person ? "work.side.team.personYes" : "work.side.team.reviewYes", {
				reader, head: head.slice(0, 7),
			});
	return (
		<p className={cn("min-w-0 basis-full whitespace-pre-wrap [overflow-wrap:anywhere]", state === "not-yet" && "text-status-warn")}>
			{words}
		</p>
	);
}

const NUMBER_CHIP_CLASS =
	"inline-flex max-w-full items-center [overflow-wrap:anywhere] rounded border border-border/70 bg-background/60 px-1.5 py-px text-[10px] leading-4 text-muted-foreground tabular-nums";

/** The whole row is the target; its chips lie above it. */
const ROW_TARGET_CLASS =
	"absolute inset-0 cursor-pointer rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring/50";

/** The Team tab of a conversation's right side (#2651): one row per job for
 * an agent that manages others, grouped into Waits for you, In progress, and
 * a folded Finished section at the end. */
export function WorkSideTeam({ agent }: { agent: Agent }) {
	const { waiting, inProgress, finished } = useWorkSideTeam(agent);
	const select = useWorkConversationStore((state) => state.select);
	const [finishedOpen, setFinishedOpen] = useState(false);
	const nowMs = Date.now();
	const empty =
		waiting.length === 0 && inProgress.length === 0 && finished.length === 0;

	if (empty) return <WorkSideTeamEmpty leadAgentId={agent.id} />;

	return (
		<ScrollArea
			className="min-h-0 flex-1"
			// Block, not Radix's display:table: a long title or computer name
			// would widen the list past a narrow pane and cut every row's end.
			viewportClassName="[&>div]:block! [&>div]:min-w-0"
		>
			<div
				data-slot="work-side-team"
				className="flex flex-col gap-5 px-3 py-3"
			>
				{waiting.length > 0 && (
					<TeamSection
						heading={t("work.side.team.waitsForYou")}
						rows={waiting}
						nowMs={nowMs}
						onSelect={select}
					/>
				)}
				{inProgress.length > 0 && (
					<TeamSection
						heading={t("work.side.team.inProgress")}
						rows={inProgress}
						nowMs={nowMs}
						onSelect={select}
					/>
				)}
				{finished.length > 0 && (
					<section className="flex flex-col gap-1">
						<button
							type="button"
							aria-expanded={finishedOpen}
							onClick={() => setFinishedOpen((open) => !open)}
							className="inline-flex self-start items-center gap-1.5 rounded-md py-1 pr-2 pl-2.5 text-left text-meta font-medium text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground"
						>
							<DisclosureChevron open={finishedOpen} />
							<span>{t("work.side.team.finished", { count: finished.length })}</span>
						</button>
						{finishedOpen && (
							<ul className="flex flex-col gap-0.5">
								{finished.map((row) => (
									<TeamRow
										key={row.key}
										row={row}
										nowMs={nowMs}
										onSelect={select}
									/>
								))}
							</ul>
						)}
					</section>
				)}
			</div>
		</ScrollArea>
	);
}

function TeamSection({
	heading,
	rows,
	nowMs,
	onSelect,
}: {
	heading: string;
	rows: readonly TeamJobRow[];
	nowMs: number;
	onSelect(key: string): void;
}) {
	return (
		<section className="flex flex-col gap-1">
			<h2 className="m-0 px-2 pl-7 text-meta font-medium text-muted-foreground">
				{heading}
			</h2>
			<ul className="flex flex-col gap-0.5">
				{rows.map((row) => (
					<TeamRow key={row.key} row={row} nowMs={nowMs} onSelect={onSelect} />
				))}
			</ul>
		</section>
	);
}

function TeamRow({
	row,
	nowMs,
	onSelect,
}: {
	row: TeamJobRow;
	nowMs: number;
	onSelect(key: string): void;
}) {
	const when = formatJobTime(row, nowMs);
	const { selectKey, issueUrl } = row;
	const openIssue = !selectKey && issueUrl ? () => void openExternalUrl(issueUrl) : undefined;
	const agentsLabel =
		row.agentTitles.length > 0 ? listOf(row.agentTitles) : undefined;
	const showIssueNumber =
		row.issueNumber !== undefined && row.title !== `#${row.issueNumber}`;
	const hasMeta =
		agentsLabel !== undefined ||
		row.runsOn.length > 0 ||
		showIssueNumber ||
		row.pullRequests.length > 0;
	// The list's own words for it (#4301).
	const subtitle = row.subtitle ?? (row.unconfirmed ? t("work.conversations.deliveryUnconfirmed") : undefined);

	return (
		<li className={cn("group/job relative rounded-md", (selectKey || openIssue) && "transition-colors hover:bg-glass-tint-hover")}>
			{selectKey && <button
				type="button"
				aria-label={row.title}
				onClick={() => onSelect(selectKey)}
				className={ROW_TARGET_CLASS}
			/>}
			{/* Nobody's conversation to open: the row is the issue's link. */}
			{openIssue && issueUrl && (
				<LinkMenu url={issueUrl} onOpen={openIssue}>
					<button
						type="button"
						role="link"
						aria-label={row.title}
						title={issueUrl}
						onClick={openIssue}
						className={ROW_TARGET_CLASS}
					/>
				</LinkMenu>
			)}
			<div className="pointer-events-none relative flex min-w-0 items-start gap-2.5 px-2 py-2">
				{row.provider ? <AgentActivityGlyph
					size={14}
					provider={row.provider}
					activity={row.glyphState}
					className="mt-0.5 h-4 items-center"
				/> : <span className="w-3.5 shrink-0" />}
				<div className="flex min-w-0 flex-1 flex-col gap-0.5">
					<div className="flex min-w-0 items-baseline gap-2">
						<span
							className={cn(
								"min-w-0 flex-1 text-xs text-foreground",
								row.progress || !selectKey ? "[overflow-wrap:anywhere]" : "truncate",
								row.waits ? "font-medium" : "font-normal",
								openIssue && "underline-offset-2 group-hover/job:underline",
							)}
						>
							{row.title}
						</span>
						{when && (
							<span className="shrink-0 text-meta text-muted-foreground tabular-nums">
								{when}
							</span>
						)}
					</div>
					{row.progress && (
						<p className="text-meta text-muted-foreground [overflow-wrap:anywhere]">{row.progress}</p>
					)}
					{subtitle && (
						<p
							className={cn(
								"m-0 min-w-0 text-meta [overflow-wrap:anywhere]",
								row.waits
									? "line-clamp-2 text-foreground/90"
									: // That delivery was not confirmed is read whole, though nothing waits.
										row.unconfirmed ? "line-clamp-2 text-muted-foreground" : "truncate text-muted-foreground",
							)}
						>
							{subtitle}
						</p>
					)}
					{hasMeta && (
						<div className="mt-0.5 flex min-w-0 flex-wrap items-center gap-1.5 text-meta text-muted-foreground">
							{agentsLabel && <span className="truncate">{agentsLabel}</span>}
							{/* Never cut: a computer's name goes whole to the next line.
							    A job with agents elsewhere too names who is there. */}
							{row.runsOn.map((place) => (
								<span key={place.words} className="max-w-full break-words">
									<WholeWords
										text={
											place.agentTitles.length > 0
												? `${listOf(place.agentTitles)} ${place.words}`
												: place.words
										}
									/>
								</span>
							))}
							{showIssueNumber &&
								(row.issueUrl ? (
									<button
										type="button"
										onClick={(event) => {
											event.stopPropagation();
											void openExternalUrl(row.issueUrl!);
										}}
										className={cn(
											NUMBER_CHIP_CLASS,
											"pointer-events-auto relative z-10 hover:border-border hover:text-foreground",
										)}
									>
										{`#${row.issueNumber}`}
									</button>
								) : (
									<span className={NUMBER_CHIP_CLASS}>
										{`#${row.issueNumber}`}
									</span>
								))}
							{row.pullRequests.map((pr) => {
								const label = pullRequestLabel(pr);
								const chip = pr.url ? (
									<button
										type="button"
										onClick={(event) => {
											event.stopPropagation();
											void openExternalUrl(pr.url!);
										}}
										className={cn(
											NUMBER_CHIP_CLASS,
											"pointer-events-auto relative z-10 hover:border-border",
											pr.checksFailed ? "text-status-warn" : "hover:text-foreground",
										)}
									>
										{label}
									</button>
								) : (
									<span className={NUMBER_CHIP_CLASS}>{label}</span>
								);
								return (
									<Fragment key={pr.number}>
										{chip}
										{pr.review && <ReviewLine review={pr.review} />}
									</Fragment>
								);
							})}
						</div>
					)}
				</div>
			</div>
		</li>
	);
}
