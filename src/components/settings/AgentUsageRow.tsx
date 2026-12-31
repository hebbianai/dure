import { type ReactNode, useState } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import {
	type DetailTableRowSpec,
	UsageDetailTable,
} from "@/components/settings/UsageDetailTable";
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
	readonly note: string | null;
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
	if (
		!compaction ||
		compaction.paired === 0 ||
		compaction.medianBeforeTokens === null ||
		compaction.medianAfterTokens === null
	) {
		return { primary: UNAVAILABLE, note: null };
	}
	const note =
		compaction.paired < compaction.count
			? t("settings.stats.byAgent.compactionPairedFrom", {
					paired: compaction.paired.toLocaleString(),
					count: compaction.count.toLocaleString(),
				})
			: null;
	return {
		primary: `${fmtTokens(compaction.medianBeforeTokens)} → ${fmtTokens(compaction.medianAfterTokens)}`,
		note,
	};
}

function fmtCompactionElapsed(
	compaction: AccountUsageCompaction | null,
	complete: boolean,
): string {
	if (!compaction) return UNAVAILABLE;
	if (compaction.intervals > 0 && compaction.medianIntervalMs !== null) {
		return formatCompactionElapsedMs(compaction.medianIntervalMs, currentLang());
	}
	if (compaction.count === 1 && complete) return "";
	return UNAVAILABLE;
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

function metricCells({
	totals,
	complete,
	shares,
	showShares,
	muted,
}: {
	totals: AccountUsageTotals | null;
	complete: boolean;
	shares?: readonly [number | null, number | null];
	showShares: boolean;
	muted?: boolean;
}) {
	const present = totals !== null;
	const tone = muted ? "text-muted-foreground" : "text-foreground";
	return (
		<>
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
		</>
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
	const detailRows: DetailTableRowSpec[] = rows.map((row) => ({
		key: row.key,
		label: row.label,
		dataRow: row.dataRow,
		currentCells: metricCells({
			totals: row.current,
			complete: currentComplete,
			shares: row.currentShares,
			showShares,
		}),
		previousCells: hasCompare
			? metricCells({
					totals: row.previous,
					complete: previousComplete,
					shares: row.previousShares,
					showShares,
					muted: true,
				})
			: undefined,
	}));

	return (
		<UsageDetailTable
			heading={heading}
			labelHeader={labelHeader}
			metricColCount={showShares ? 7 : 5}
			rows={detailRows}
			hasCompare={hasCompare}
			metricHeaders={
				<>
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
		/>
	);
}

function compactionCells({
	compaction,
	complete,
	muted,
}: {
	compaction: AccountUsageCompaction | null;
	complete: boolean;
	muted?: boolean;
}) {
	const tone = muted ? "text-muted-foreground" : "text-foreground";
	const input = fmtCompactionInput(compaction);
	return (
		<>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				{fmtCompactionCount(compaction)}
			</td>
			<td className={`py-1 px-1.5 text-right ${tone}`}>
				<span>{input.primary}</span>
				{input.note && (
					<span className="ml-1.5 text-muted-foreground">{input.note}</span>
				)}
			</td>
			<td className={`py-1 pl-1.5 text-right ${tone}`}>
				{fmtCompactionElapsed(compaction, complete)}
			</td>
		</>
	);
}

/** Compact per-model compaction summary folded into expanded agent details. */
function CompactionTable({
	rows,
	currentComplete,
	previousComplete,
	hasCompare,
}: {
	rows: readonly CompactionRowSpec[];
	currentComplete: boolean;
	previousComplete: boolean;
	hasCompare: boolean;
}) {
	const detailRows: DetailTableRowSpec[] = rows.map((row) => ({
		key: row.key,
		label: row.label,
		dataRow: row.dataRow,
		currentCells: compactionCells({
			compaction: row.current,
			complete: currentComplete,
		}),
		previousCells: hasCompare
			? compactionCells({
					compaction: row.previous,
					complete: previousComplete,
					muted: true,
				})
			: undefined,
	}));

	return (
		<UsageDetailTable
			heading={t("settings.stats.byAgent.compactionHeading")}
			labelHeader={t("settings.stats.byAgent.colModel")}
			metricColCount={3}
			rows={detailRows}
			hasCompare={hasCompare}
			dataAttr="compaction"
			note={t("settings.stats.byAgent.compactionNote")}
			metricHeaders={
				<>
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
		/>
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
									currentComplete={currentComplete}
									previousComplete={previousComplete}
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
