import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { AgentUsageRow } from "@/components/settings/AgentUsageRow";
import {
	useAgentUsageByAgent,
	type UseAgentUsageByAgentOptions,
} from "@/components/settings/useAgentUsageByAgent";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { RefreshButton } from "@/components/ui/refresh-button";
import {
	Select,
	SelectContent,
	SelectItem,
	SelectTrigger,
	SelectValue,
} from "@/components/ui/select";
import { t } from "@/lib/i18n";
import {
	type DureBackendProfileSummary,
	sshHostOfProfile,
} from "@/lib/ipc/dureBackendProfiles";
import { usageProviderName } from "@/lib/usage/accountUsageProfiles";
import {
	AGENT_USAGE_HOUR_OPTIONS,
	type AgentUsageHours,
} from "@/lib/usage/agentUsageReport";
import type { SshHostConfig } from "@/types";
import type { AccountUsageByAgentProvider } from "../../../cli/lib/contracts/account-usage-by-agent.mjs";

function formatDurationLabel(hours: AgentUsageHours): string {
	if (hours >= 168 && hours % 24 === 0) {
		return t("settings.stats.byAgent.spanDurationDays", { n: hours / 24 });
	}
	return t("settings.stats.byAgent.spanDurationHours", { n: hours });
}

function formatSpanOptionLabel(hours: AgentUsageHours): string {
	return t("settings.stats.byAgent.spanLast", {
		span: formatDurationLabel(hours),
	});
}

function backendDisplayName(
	profile: DureBackendProfileSummary,
	profiles: readonly DureBackendProfileSummary[],
	hosts: readonly SshHostConfig[],
): string {
	if (profile.kind === "local") {
		return t("settings.stats.byAgent.localBackend");
	}
	const host = sshHostOfProfile(profile, profiles, hosts);
	return host?.name || profile.id;
}

/**
 * On-demand per-agent usage detail for one backend at a time (#5199).
 * Rendered only after the user explicitly opens the Usage by agent disclosure
 * in Settings → Stats and usage.
 */
export function AgentUsageSection({
	providerId,
	sshHosts = [],
	initialHours,
	initialBackendId,
	defaultExpandedAgentKeys,
	listProfiles,
	readUsage,
}: {
	readonly providerId?: AccountUsageByAgentProvider;
	readonly sshHosts?: readonly SshHostConfig[];
	readonly initialHours?: AgentUsageHours;
	readonly initialBackendId?: string;
	readonly defaultExpandedAgentKeys?: readonly string[];
	readonly listProfiles?: UseAgentUsageByAgentOptions["listProfiles"];
	readonly readUsage?: UseAgentUsageByAgentOptions["readUsage"];
}) {
	const {
		profiles,
		selectedBackendId,
		setSelectedBackendId,
		hours,
		setHours,
		state,
		reload,
	} = useAgentUsageByAgent({
		providerId,
		initialHours,
		initialBackendId,
		listProfiles,
		readUsage,
	});

	const spanLabel = formatDurationLabel(hours);
	const selectedProfile = profiles.find((p) => p.id === selectedBackendId);
	const selectedBackendLabel = selectedProfile
		? backendDisplayName(selectedProfile, profiles, sshHosts)
		: (selectedBackendId ?? t("settings.stats.byAgent.localBackend"));
	const expandedSet = defaultExpandedAgentKeys
		? new Set(defaultExpandedAgentKeys)
		: null;

	return (
		<Card
			className="flex flex-col gap-3 rounded-[14px]"
			data-section="usage-by-agent"
		>
			<div className="flex flex-wrap items-center justify-between gap-2">
				<div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
					{profiles.length > 1 && selectedBackendId ? (
						<Select
							value={selectedBackendId}
							onValueChange={(value) => setSelectedBackendId(value)}
						>
							<SelectTrigger
								className="w-[168px]"
								aria-label={t("settings.stats.byAgent.backend")}
							>
								<SelectValue />
							</SelectTrigger>
							<SelectContent>
								{profiles.map((profile) => (
									<SelectItem key={profile.id} value={profile.id}>
										{backendDisplayName(profile, profiles, sshHosts)}
									</SelectItem>
								))}
							</SelectContent>
						</Select>
					) : (
						<span className="text-sm font-medium text-foreground">
							{selectedBackendLabel}
						</span>
					)}
					{providerId && (
						<Badge size="sm" variant="secondary" className="gap-1">
							<ProviderGlyph provider={providerId} className="size-3" />
							{usageProviderName(providerId)}
						</Badge>
					)}
				</div>

				<div className="flex flex-wrap items-center gap-2">
					<Select
						value={String(hours)}
						onValueChange={(value) => {
							const parsed = Number(value) as AgentUsageHours;
							if (AGENT_USAGE_HOUR_OPTIONS.includes(parsed)) {
								setHours(parsed);
							}
						}}
					>
						<SelectTrigger
							className="w-[136px]"
							aria-label={t("settings.stats.byAgent.span")}
						>
							<SelectValue />
						</SelectTrigger>
						<SelectContent>
							{AGENT_USAGE_HOUR_OPTIONS.map((option) => (
								<SelectItem key={option} value={String(option)}>
									{formatSpanOptionLabel(option)}
								</SelectItem>
							))}
						</SelectContent>
					</Select>

					<RefreshButton
						disabled={!selectedBackendId}
						busy={state.phase === "loading"}
						onClick={reload}
					/>
				</div>
			</div>

			{state.phase === "loading" && (
				<span className="text-xs text-muted-foreground">
					{t("settings.stats.byAgent.loading")}
				</span>
			)}

			{state.phase === "noBackend" && (
				<span className="text-xs text-muted-foreground">
					{t("settings.stats.byAgent.noBackend")}
				</span>
			)}

			{state.phase === "unsupported" && (
				<span className="text-xs text-muted-foreground">
					{t("settings.stats.byAgent.unsupportedHost")}
				</span>
			)}

			{state.phase === "failed" && (
				<div
					role="status"
					className="flex flex-wrap items-center gap-2 text-xs text-destructive"
				>
					<span>
						{t("settings.stats.byAgent.failed", { message: state.message })}
					</span>
					<Button type="button" size="xs" variant="outline" onClick={reload}>
						{t("common.retry")}
					</Button>
				</div>
			)}

			{state.phase === "ready" && (
				<>
					{!state.report.compareSupported && (
						<p className="text-xs text-muted-foreground">
							{t("settings.stats.byAgent.olderCompare", {
								host: selectedBackendLabel,
							})}
						</p>
					)}
					{state.report.compareSupported && !state.report.modelsSupported && (
						<p className="text-xs text-muted-foreground">
							{t("settings.stats.byAgent.olderModels", {
								host: selectedBackendLabel,
							})}
						</p>
					)}
					{!state.report.currentComplete && (
						<div
							role="status"
							className="flex flex-wrap items-center gap-2 rounded-[8px] border border-border bg-secondary/40 px-3 py-2 text-xs text-muted-foreground"
						>
							<span>
								{t("settings.stats.byAgent.incompleteCurrent", {
									span: spanLabel,
								})}{" "}
								{state.report.currentResumable
									? t("settings.stats.byAgent.incompleteCurrentRetry")
									: t("settings.stats.byAgent.incompleteCurrentSmaller")}
							</span>
							{state.report.currentResumable && (
								<Button
									type="button"
									size="xs"
									variant="outline"
									onClick={reload}
								>
									{t("common.retry")}
								</Button>
							)}
						</div>
					)}
					{state.report.hasCompare &&
						state.report.previousComplete === false && (
							<p
								role="status"
								className="rounded-[8px] border border-border bg-secondary/40 px-3 py-2 text-xs text-muted-foreground"
							>
								{t("settings.stats.byAgent.incompletePrevious", {
									span: spanLabel,
								})}
							</p>
						)}

					{state.report.agents.length === 0 ? (
						state.report.currentComplete && (
							<span className="text-xs text-muted-foreground">
								{t("settings.stats.byAgent.empty", {
									backend: selectedBackendLabel,
									span: spanLabel,
								})}
							</span>
						)
					) : (
						<div className="divide-y divide-border overflow-hidden rounded-[12px] border border-border">
							{state.report.agents.map((agent) => (
								<AgentUsageRow
									key={agent.key}
									agent={agent}
									currentComplete={state.report.currentComplete}
									previousComplete={state.report.previousComplete ?? false}
									hasCompare={state.report.hasCompare}
									spanLabel={spanLabel}
									defaultExpanded={expandedSet?.has(agent.key) ?? false}
								/>
							))}
						</div>
					)}

					<p className="border-t border-border pt-2 text-[11px] leading-relaxed text-muted-foreground">
						{state.report.hasUncertain
							? `${t("settings.stats.byAgent.legendUncertain")} `
							: ""}
						{t("settings.stats.byAgent.legendCaveat")}
					</p>
				</>
			)}
		</Card>
	);
}
