import { TriangleAlert, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { useWorkRecoveryRisks } from "@/components/work/useWorkRecoveryRisks";
import { t } from "@/lib/i18n";
import { usageDurationLabel } from "@/lib/usage/usageLabels";
import { fmtReset } from "@/lib/usage/usageMeter";
import { type Agent, PROVIDERS } from "@/types";

const MAX_NAMED_AGENTS = 3;

function formatAgents(agents: readonly Agent[]): string {
	const shown = agents
		.slice(0, MAX_NAMED_AGENTS)
		.map((agent) => agent.name)
		.join(", ");
	const remaining = agents.length - MAX_NAMED_AGENTS;
	return remaining > 0 ? `${shown} +${remaining}` : shown;
}

/** Quiet, grouped proactive banner in Work when a server login running live
 * agents nears or reaches its limit without automatic account recovery. */
export function WorkRecoveryRiskBanner() {
	const { risks, busyId, error, quickEnable, dismiss, openSettings } =
		useWorkRecoveryRisks();
	const primary = risks[0];
	if (!primary) return null;

	const nowSec = Date.now() / 1000;
	const reset = primary.resetsAtMs
		? usageDurationLabel(fmtReset(primary.resetsAtMs / 1000, nowSec))
		: null;
	const windowLabel =
		primary.window === "weekly"
			? t("usage.window.weekly")
			: t("usage.window.fiveHour");
	const message = reset
		? t("work.recoveryRisk.messageWithReset", {
				server: primary.backendName,
				provider: PROVIDERS[primary.provider].label,
				login: primary.loginName,
				window: windowLabel,
				pct: Math.round(primary.usedPercent),
				reset: t("usage.reset.inlineShort", { reset }),
				count: primary.agents.length,
				names: formatAgents(primary.agents),
			})
		: t("work.recoveryRisk.message", {
				server: primary.backendName,
				provider: PROVIDERS[primary.provider].label,
				login: primary.loginName,
				window: windowLabel,
				pct: Math.round(primary.usedPercent),
				count: primary.agents.length,
				names: formatAgents(primary.agents),
			});
	const busy = busyId === primary.id;
	const singleAlternative =
		primary.canQuickEnable && primary.alternatives.length === 1
			? primary.alternatives[0]
			: undefined;
	const remaining = risks.length - 1;

	return (
		<div
			role="status"
			data-slot="work-recovery-risk-banner"
			className="flex shrink-0 flex-col gap-1 border-b border-glass-hairline bg-surface-subtle/60 px-3.5 py-2 text-xs"
		>
			<div className="flex flex-wrap items-center justify-between gap-2">
				<div className="flex min-w-0 flex-1 items-center gap-2">
					<TriangleAlert
						aria-hidden="true"
						className="size-3.5 shrink-0 text-status-warn"
					/>
					<span className="min-w-0 break-words text-foreground">{message}</span>
					{remaining > 0 && (
						<button
							type="button"
							className="shrink-0 text-meta text-muted-foreground underline underline-offset-4 hover:text-foreground"
							onClick={() => openSettings(risks[1])}
						>
							{t("work.recoveryRisk.more", { count: remaining })}
						</button>
					)}
				</div>
				<div className="flex shrink-0 items-center gap-1.5">
					{primary.canQuickEnable && (
						<Button
							size="xs"
							variant="default"
							disabled={busy}
							onClick={() => void quickEnable(primary)}
						>
							{t("work.recoveryRisk.quickEnable", {
								account: singleAlternative?.name ?? primary.loginName,
							})}
						</Button>
					)}
					<Button
						size="xs"
						variant="outline"
						disabled={busy}
						onClick={() => openSettings(primary)}
					>
						{t("work.recoveryRisk.configure")}
					</Button>
					<IconButton
						title={t("common.close")}
						showTooltip={false}
						disabled={busy}
						onClick={() => dismiss(primary)}
					>
						<X />
					</IconButton>
				</div>
			</div>
			{error?.id === primary.id && (
				<p role="alert" className="pl-5 text-meta text-destructive">
					{error.message}
				</p>
			)}
		</div>
	);
}
