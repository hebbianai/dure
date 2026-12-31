import { type ReactNode, useState } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { Badge } from "@/components/ui/badge";
import { Disclosure } from "@/components/ui/disclosure";
import { Titled } from "@/components/ui/tooltip";
import { currentLang, t } from "@/lib/i18n";
import { usageProviderName } from "@/lib/usage/accountUsageProfiles";
import {
	type AgentUsageEntryView,
	type AgentUsageWindowTotals,
	formatCompactionElapsedMs,
	missingWindowMetric,
} from "@/lib/usage/agentUsageReport";
import { fmtTokens } from "@/lib/usage/usageMeter";
import {
	type AccountUsageByAgentProvider,
	type AccountUsageCompaction,
	type AccountUsageTotals,
	accountUsageTokens,
} from "../../../cli/lib/contracts/account-usage-by-agent.mjs";

const UNAVAILABLE = "—";

interface UsageMetricRowSpec {
	readonly key: string;
	readonly label: ReactNode;
	readonly current: AccountUsageTotals | null;
	readonly previous: AccountUsageTotals | null;
	readonly currentShares?: readonly [number | null, number | null];
	readonly previousShares?: readonly [number | null, number | null];
	readonly dataRow?: string;
}

interface CompactionRowSpec {
	readonly key: string;
	readonly label: ReactNode;
	readonly current: AccountUsageCompaction | null;
	readonly previous: AccountUsageCompaction | null;
	readonly dataRow: string;
}

interface CompactionCellText {
	readonly primary: string;
	readonly coverage: string | null;
}

function fmtCell(
	value: number | null | undefined,
	present: boolean,
	complete: boolean,
	compact: boolean,
): string {
	if (!present) {
		return missingWindowMetric(complete) === "zero" ? "0" : UNAVAILABLE;
	}
	if (value === null || value === undefined) return UNAVAILABLE;
	return compact ? fmtTokens(value) : value.toLocaleString();
}

function fmtShare(value: number | null): string {
	if (value === null) return UNAVAILABLE;
	return new Intl.NumberFormat(currentLang(), {
		style: "percent",
		maximumFractionDigits: 1,
	}).format(value);
}

function renderModelLabel(
	providerId: AccountUsageByAgentProvider,
	model: string | null,
): ReactNode {
	return (
		<span className="inline-flex items-center gap-1.5">
			<ProviderGlyph provider={providerId} className="size-3" />
			<span className="font-mono">
				{model ?? t("settings.stats.byAgent.unknownModel")}
			</span>
		</span>
	);
}

function fmtCompactionCount(compaction: AccountUsageCompaction | null): string {
	return compaction ? compaction.count.toLocaleString() : UNAVAILABLE;
}

function fmtCompactionInput(
	compaction: AccountUsageCompaction | null,
): CompactionCellText {
	if (!compaction || compaction.count === 0) {
		return { primary: UNAVAILABLE, coverage: null };
	}
	const coverage = t("settings.stats.byAgent.compactionPairedCoverage", {
		paired: compaction.paired.toLocaleString(),
		count: compaction.count.toLocaleString(),
	});
	if (
		compaction.paired > 0 &&
		compaction.medianBeforeTokens !== null &&
		compaction.medianAfterTokens !== null
	) {
		return {
			primary: `${fmtTokens(compaction.medianBeforeTokens)} → ${fmtTokens(compaction.medianAfterTokens)}`,
			coverage,
		};
	}
	return { primary: UNAVAILABLE, coverage };
}

function fmtCompactionElapsed(
	compaction: AccountUsageCompaction | null,
): CompactionCellText {
	if (!compaction || compaction.count === 0) {
		return { primary: UNAVAILABLE, coverage: null };
	}
	const coverage = t(
		compaction.intervals === 1
			? "settings.stats.byAgent.compactionIntervalsOne"
			: "settings.stats.byAgent.compactionIntervals",
		{ n: compaction.intervals.toLocaleString() },
	);
	if (compaction.intervals > 0 && compaction.medianIntervalMs !== null) {
		return {
			primary: formatCompactionElapsedMs(
				compaction.medianIntervalMs,
				currentLang(),
			),
			coverage,
		};
	}
	return { primary: UNAVAILABLE, coverage };
}

function callsText(calls: number): string {
	return t(
		calls === 1
			? "settings.stats.byAgent.callsOne"
			: "settings.stats.byAgent.calls",
		{ n: calls.toLocaleString() },
	);
}

function windowSummary(
	totals: AgentUsageWindowTotals | null,
	complete: boolean,
): { tokens: string; calls: string | null } {
	if (!totals) {
		return missingWindowMetric(complete) === "zero"
			? { tokens: "0", calls: callsText(0) }
			: { tokens: UNAVAILABLE, calls: null };
	}
	return { tokens: fmtTokens(totals.totalTokens), calls: callsText(totals.calls) };
}

function hasTotalsActivity(totals: AccountUsageTotals | null): boolean {
	return (
		totals !== null && (totals.calls > 0 || accountUsageTokens(totals) > 0)
	);
}

/** One-line inline split summary showing only non-zero parts when non-own calls exist. */
function inlineSplitSummary(
	current: AgentUsageWindowTotals | null,
): string | null {
	const parts = current?.breakdown;
	if (!parts || (parts.forks.calls === 0 && parts.unknown.calls === 0)) {
		return null;
	}
	const items = (
		[
			[parts.itself, t("settings.stats.byAgent.sourceItself")],
			[parts.forks, t("settings.stats.byAgent.sourceForks")],
			[parts.unknown, t("settings.stats.byAgent.sourceUnknown")],
		] as const
	)
		.filter(([totals]) => totals.calls > 0 || accountUsageTokens(totals) > 0)
		.map(([totals, label]) => `${label} ${fmtTokens(accountUsageTokens(totals))}`);
	return items.length > 0 ? items.join(" · ") : null;
}

function MetricLine({
	label,
	totals,
	complete,
	shares,
	showShares,
	muted,
	dataAttr,
}: {
	label: ReactNode;
	totals: AccountUsageTotals | null;
	complete: boolean;
	shares?: readonly [number | null, number | null];
	showShares: boolean;
	muted?: boolean;
	dataAttr?: string;
}) {
	const present = totals !== null;
	const tone = muted ? "text-muted-foreground" : "text-foreground";
	return (
		<tr className={muted ? "text-muted-foreground" : undefined} data-usage-row={dataAttr}>
			<td className={muted ? "py-1 pr-3 pl-5" : `py-1 pr-3 ${tone}`}>{label}</td>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				{fmtCell(totals?.calls, present, complete, false)}
			</td>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				{fmtCell(totals?.input, present, complete, true)}
			</td>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				{fmtCell(totals?.cached, present, complete, true)}
			</td>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				{fmtCell(totals?.cacheWrite, present, complete, true)}
			</td>
			<td className={`py-1 ${showShares ? "px-1.5" : "pl-1.5"} text-right ${tone}`}>
				{fmtCell(totals?.output, present, complete, true)}
			</td>
			{showShares && (
				<>
					<td className={`py-1 px-1.5 text-right ${tone}`}>
						{fmtShare(shares?.[0] ?? null)}
					</td>
					<td className={`py-1 pl-1.5 text-right ${tone}`}>
						{fmtShare(shares?.[1] ?? null)}
					</td>
				</>
			)}
		</tr>
	);
}

/** Shared table shell for expanded agent detail tables. */
function UsageDetailTable({
	heading,
	headers,
	children,
	note,
	dataAttr,
}: {
	heading?: string;
	headers: ReactNode;
	children: ReactNode;
	note?: string;
	dataAttr?: string;
}) {
	return (
		<div className="flex flex-col gap-1" data-usage-table={dataAttr}>
			{heading && (
				<span className="text-[11px] font-medium text-muted-foreground">
					{heading}
				</span>
			)}
			<div className="overflow-x-auto">
				<table className="w-full border-collapse text-left text-[11px] tabular-nums [&_th]:whitespace-nowrap [&_td]:whitespace-nowrap">
					<thead>
						<tr className="border-b border-border/60 text-muted-foreground">
							{headers}
						</tr>
					</thead>
					<tbody className="divide-y divide-border/40">{children}</tbody>
				</table>
			</div>
			{note && (
				<p className="text-[11px] leading-relaxed text-muted-foreground">
					{note}
				</p>
			)}
		</div>
	);
}

/** Shared compact metric table used for source split, models, and logins. */
function UsageMetricTable({
	heading,
	labelHeader,
	rows,
	currentComplete,
	previousComplete,
	hasCompare,
	showShares = false,
}: {
	heading?: string;
	labelHeader: string;
	rows: readonly UsageMetricRowSpec[];
	currentComplete: boolean;
	previousComplete: boolean;
	hasCompare: boolean;
	showShares?: boolean;
}) {
	return (
		<UsageDetailTable
			heading={heading}
			headers={
				<>
					<th className="py-1 pr-3 font-medium">{labelHeader}</th>
					<th className="py-1 px-1.5 text-right font-medium">
						{t("settings.stats.byAgent.colCalls")}
					</th>
					<th className="py-1 px-1.5 text-right font-medium">
						{t("settings.stats.byAgent.colInput")}
					</th>
					<th className="py-1 px-1.5 text-right font-medium">
						{t("settings.stats.byAgent.colCached")}
					</th>
					<th className="py-1 px-1.5 text-right font-medium">
						{t("settings.stats.byAgent.colWrites")}
					</th>
					<th
						className={`py-1 ${showShares ? "px-1.5" : "pl-1.5"} text-right font-medium`}
					>
						{t("settings.stats.byAgent.colOutput")}
					</th>
					{showShares && (
						<>
							<th className="py-1 px-1.5 text-right font-medium">
								<Titled title={t("settings.stats.byAgent.modelShareHint")}>
									<span>{t("settings.stats.byAgent.colModelShare")}</span>
								</Titled>
							</th>
							<th className="py-1 pl-1.5 text-right font-medium">
								<Titled title={t("settings.stats.byAgent.forkShareHint")}>
									<span>{t("settings.stats.byAgent.colForkShare")}</span>
								</Titled>
							</th>
						</>
					)}
				</>
			}
		>
			{rows.map((row) => (
				<MetricPair
					key={row.key}
					row={row}
					currentComplete={currentComplete}
					previousComplete={previousComplete}
					hasCompare={hasCompare}
					showShares={showShares}
				/>
			))}
		</UsageDetailTable>
	);
}

function MetricPair({
	row,
	currentComplete,
	previousComplete,
	hasCompare,
	showShares,
}: {
	row: UsageMetricRowSpec;
	currentComplete: boolean;
	previousComplete: boolean;
	hasCompare: boolean;
	showShares: boolean;
}) {
	return (
		<>
			<MetricLine
				label={row.label}
				totals={row.current}
				complete={currentComplete}
				shares={row.currentShares}
				showShares={showShares}
				dataAttr={row.dataRow}
			/>
			{hasCompare && (
				<MetricLine
					label={t("settings.stats.byAgent.previousRow")}
					totals={row.previous}
					complete={previousComplete}
					shares={row.previousShares}
					showShares={showShares}
					muted
					dataAttr={row.dataRow ? `${row.dataRow}:previous` : undefined}
				/>
			)}
		</>
	);
}

function CompactionCell({
	cell,
	className,
}: {
	cell: CompactionCellText;
	className: string;
}) {
	return (
		<td className={className}>
			<span>{cell.primary}</span>
			{cell.coverage && (
				<span className="ml-1.5 text-muted-foreground">{cell.coverage}</span>
			)}
		</td>
	);
}

function CompactionLine({
	label,
	compaction,
	muted,
	dataAttr,
}: {
	label: ReactNode;
	compaction: AccountUsageCompaction | null;
	muted?: boolean;
	dataAttr: string;
}) {
	const tone = muted ? "text-muted-foreground" : "text-foreground";
	return (
		<tr
			className={muted ? "text-muted-foreground" : undefined}
			data-usage-row={dataAttr}
		>
			<td className={muted ? "py-1 pr-3 pl-5" : `py-1 pr-3 ${tone}`}>{label}</td>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				{fmtCompactionCount(compaction)}
			</td>
			<CompactionCell
				cell={fmtCompactionInput(compaction)}
				className={`py-1 px-1.5 text-right ${tone}`}
			/>
			<CompactionCell
				cell={fmtCompactionElapsed(compaction)}
				className={`py-1 pl-1.5 text-right ${tone}`}
			/>
		</tr>
	);
}

function CompactionPair({
	row,
	hasCompare,
}: {
	row: CompactionRowSpec;
	hasCompare: boolean;
}) {
	return (
		<>
			<CompactionLine
				label={row.label}
				compaction={row.current}
				dataAttr={row.dataRow}
			/>
			{hasCompare && (
				<CompactionLine
					label={t("settings.stats.byAgent.previousRow")}
					compaction={row.previous}
					muted
					dataAttr={`${row.dataRow}:previous`}
				/>
			)}
		</>
	);
}

/** Compact per-model compaction summary folded into expanded agent details. */
function CompactionTable({
	rows,
	hasCompare,
}: {
	rows: readonly CompactionRowSpec[];
	hasCompare: boolean;
}) {
	return (
		<UsageDetailTable
			heading={t("settings.stats.byAgent.compactionHeading")}
			dataAttr="compaction"
			note={t("settings.stats.byAgent.compactionNote")}
			headers={
				<>
					<th className="py-1 pr-3 font-medium">
						{t("settings.stats.byAgent.colModel")}
					</th>
					<th className="py-1 px-1.5 text-right font-medium">
						{t("settings.stats.byAgent.colCompactions")}
					</th>
					<th className="py-1 px-1.5 text-right font-medium">
						<Titled title={t("settings.stats.byAgent.compactionInputHint")}>
							<span>{t("settings.stats.byAgent.colCompactionInput")}</span>
						</Titled>
					</th>
					<th className="py-1 pl-1.5 text-right font-medium">
						<Titled title={t("settings.stats.byAgent.compactionElapsedHint")}>
							<span>{t("settings.stats.byAgent.colCompactionElapsed")}</span>
						</Titled>
					</th>
				</>
			}
		>
			{rows.map((row) => (
				<CompactionPair key={row.key} row={row} hasCompare={hasCompare} />
			))}
		</UsageDetailTable>
	);
}

/** One agent's row inside the per-backend list: at-a-glance totals + prior span,
 * compact one-line own/fork/unknown split when non-own calls exist, and
 * expandable source/model/login detail from the same response. */
export function AgentUsageRow({
	agent,
	currentComplete,
	previousComplete,
	hasCompare,
	spanLabel,
	defaultExpanded = false,
}: {
	agent: AgentUsageEntryView;
	currentComplete: boolean;
	previousComplete: boolean;
	hasCompare: boolean;
	spanLabel: string;
	defaultExpanded?: boolean;
}) {
	const [detailOpen, setDetailOpen] = useState(defaultExpanded);
	const displayName =
		agent.agentId === null
			? t("settings.stats.byAgent.unattributed")
			: (agent.agentName ?? agent.agentId);
	const currentSummary = windowSummary(agent.current, currentComplete);
	const previousSummary = hasCompare
		? windowSummary(agent.previous, previousComplete)
		: null;
	const splitSummary = inlineSplitSummary(agent.current);

	const sourceRows: UsageMetricRowSpec[] = agent.hasSplit
		? (
				[
					["itself", t("settings.stats.byAgent.sourceItself")],
					["forks", t("settings.stats.byAgent.sourceForks")],
					["unknown", t("settings.stats.byAgent.sourceUnknown")],
				] as const
			)
				.map(([key, label]) => ({
					key,
					label: <span className="text-muted-foreground">{label}</span>,
					current: agent.current?.breakdown?.[key] ?? null,
					previous: agent.previous?.breakdown?.[key] ?? null,
					dataRow: `source:${key}`,
				}))
				.filter(
					(row) =>
						hasTotalsActivity(row.current) || hasTotalsActivity(row.previous),
				)
		: [];

	const modelRows: UsageMetricRowSpec[] = agent.models.map((entry) => ({
		key: entry.key,
		label: renderModelLabel(entry.providerId, entry.model),
		current: entry.current,
		previous: entry.previous,
		currentShares: [entry.currentModelShare, entry.currentForkShare],
		previousShares: [entry.previousModelShare, entry.previousForkShare],
		dataRow: `model:${entry.model ?? "unknown"}`,
	}));

	const compactionRows: CompactionRowSpec[] = agent.models
		.filter(
			(entry) =>
				entry.currentCompaction !== null || entry.previousCompaction !== null,
		)
		.map((entry) => ({
			key: entry.key,
			label: renderModelLabel(entry.providerId, entry.model),
			current: entry.currentCompaction,
			previous: entry.previousCompaction,
			dataRow: `compaction:${entry.providerId}:${entry.model ?? "unknown"}`,
		}));

	const loginRows: UsageMetricRowSpec[] = agent.logins.map((entry) => ({
		key: entry.key,
		label: (
			<span className="inline-flex items-center gap-1.5">
				<ProviderGlyph provider={entry.providerId} className="size-3" />
				<span>{usageProviderName(entry.providerId)}</span>
				<span className="text-muted-foreground">·</span>
				<span className="font-mono">
					{entry.accountId ?? t("settings.stats.byAgent.unknownLogin")}
				</span>
				{entry.uncertain && (
					<Titled title={t("settings.stats.byAgent.uncertainTitle")}>
						<span
							className="text-muted-foreground"
							aria-label={t("settings.stats.byAgent.uncertainTitle")}
						>
							?
						</span>
					</Titled>
				)}
			</span>
		),
		current: entry.current,
		previous: entry.previous,
		dataRow: `login:${entry.accountId ?? "unknown"}`,
	}));

	const hasDetail =
		sourceRows.length > 0 || modelRows.length > 0 || loginRows.length > 0;
	const detailLabel = t("settings.stats.byAgent.detailToggle");

	return (
		<div
			className="flex flex-col gap-2 px-3.5 py-3"
			data-agent-usage-row={agent.agentId ?? "unattributed"}
		>
			<div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-1.5">
				<div className="flex min-w-0 flex-1 flex-col gap-0.5">
					<div className="flex flex-wrap items-center gap-1.5">
						<span className="text-sm font-medium text-foreground break-words">
							{displayName}
						</span>
						{agent.shortId && (
							<span className="font-mono text-[11px] text-muted-foreground">
								{agent.shortId}
							</span>
						)}
						{agent.uncertain && (
							<Titled title={t("settings.stats.byAgent.uncertainTitle")}>
								<Badge
									size="sm"
									variant="secondary"
									aria-label={t("settings.stats.byAgent.uncertainTitle")}
								>
									?
								</Badge>
							</Titled>
						)}
					</div>
					{(agent.knownLoginCount > 0 || splitSummary) && (
						<div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-muted-foreground tabular-nums">
							{agent.knownLoginCount > 0 && (
								<span>
									{t(
										agent.knownLoginCount === 1
											? "settings.stats.byAgent.knownLoginsOne"
											: "settings.stats.byAgent.knownLoginsMany",
										{ n: agent.knownLoginCount },
									)}
								</span>
							)}
							{splitSummary && (
								<span data-agent-split-summary>{splitSummary}</span>
							)}
						</div>
					)}
				</div>

				<div className="flex flex-col items-end gap-0.5 text-right tabular-nums">
					<div className="flex items-baseline gap-1.5">
						<span className="text-sm font-semibold text-foreground">
							{currentSummary.tokens}
						</span>
						{currentSummary.calls && (
							<span className="text-[11px] text-muted-foreground">
								· {currentSummary.calls}
							</span>
						)}
					</div>
					{previousSummary && (
						<span className="text-[11px] text-muted-foreground">
							{t("settings.stats.byAgent.previousSpan", { span: spanLabel })}:{" "}
							{previousSummary.tokens}
							{previousSummary.calls ? ` · ${previousSummary.calls}` : ""}
						</span>
					)}
				</div>
			</div>

			{hasDetail && (
				<Disclosure
					label={detailLabel}
					size="meta"
					open={detailOpen}
					onOpenChange={setDetailOpen}
					summaryClassName="text-muted-foreground hover:text-foreground"
					bodyClassName="mt-2 flex flex-col gap-3"
				>
					{detailOpen && (
						<>
							{sourceRows.length > 0 && (
								<UsageMetricTable
									heading={t("settings.stats.byAgent.sourcesHeading")}
									labelHeader={t("settings.stats.byAgent.colSource")}
									rows={sourceRows}
									currentComplete={currentComplete}
									previousComplete={previousComplete}
									hasCompare={hasCompare}
								/>
							)}
							{modelRows.length > 0 && (
								<UsageMetricTable
									heading={t("settings.stats.byAgent.modelsHeading")}
									labelHeader={t("settings.stats.byAgent.colModel")}
									rows={modelRows}
									currentComplete={currentComplete}
									previousComplete={previousComplete}
									hasCompare={hasCompare}
									showShares
								/>
							)}
							{compactionRows.length > 0 && (
								<CompactionTable
									rows={compactionRows}
									hasCompare={hasCompare}
								/>
							)}
							{loginRows.length > 0 && (
								<UsageMetricTable
									heading={t("settings.stats.byAgent.loginsHeading")}
									labelHeader={t("settings.stats.byAgent.colLogin")}
									rows={loginRows}
									currentComplete={currentComplete}
									previousComplete={previousComplete}
									hasCompare={hasCompare}
								/>
							)}
						</>
					)}
				</Disclosure>
			)}
		</div>
	);
}
