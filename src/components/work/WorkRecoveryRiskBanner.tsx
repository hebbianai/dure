import { TriangleAlert, X } from "lucide-react";
import { useEffect, useState } from "react";
import { limitNoticeMessage, type MoveResult, moveMessage, retryMove } from "@/lib/agents/accountLimitNotice";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { createAccountRecoveryClient, type LimitMove } from "@/lib/ipc/dureAccountRecovery";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { useWorkRecoveryRisks } from "@/components/work/useWorkRecoveryRisks";
import type { AccountRecoveryRisk } from "@/lib/agents/accountRecoveryOverview";
import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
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

export function WorkRecoveryRiskBanner() {
	useEffect(() => refreshAgentRecovery(), []);
	const offers = useAgentAttention((state) => state.limitMoves);
	const [dismissed, dismissOffer] = useState<readonly string[]>([]);
	const [confirm, setConfirm] = useState<string>();
	const [moving, setMoving] = useState<LimitMove>();
	const [result, setResult] = useState<MoveResult>();
	const available = offers.filter((item) => !dismissed.includes(item.id) &&
		(item.limit.resetsAtMs ?? 0) > Date.now());
	const offer = moving ?? (result ? retryMove(result, available) : available[0]);
	async function move(item: LimitMove) {
		setMoving(item);
		try {
			const outcome = await createAccountRecoveryClient(item.profileId).move(item);
			dismissOffer((ids) => [...ids, item.id]);
			setResult({ offer: item, outcome });
		} catch {
			setResult({ offer: item });
		} finally {
			setMoving(undefined);
			setConfirm(undefined);
			refreshAgentRecovery(item.profileId);
		}
	}
	if (result || offer) {
		const confirming = offer && confirm === offer.id;
		const single = offer?.limit.count === 1;
		const notice = offer && limitNoticeMessage(offer.limit);
		return (
			<Banner>
				<div className="flex flex-wrap items-center gap-2">
					<div className="min-w-0 flex-auto basis-64 break-words text-foreground">
						{confirming
							? t(single ? "work.limit.restartOne" : "work.limit.restartMany", { target: offer.target })
							: result ? moveMessage(result, !!offer)
							: <><strong>{notice?.title ?? offer?.name}</strong> · {notice?.body}</>}
					</div>
					<div className="flex min-w-0 max-w-full items-center gap-1.5">
						{offer && (
							<Button size="xs" disabled={!!moving} className="h-auto min-h-6 min-w-0 whitespace-normal [overflow-wrap:anywhere]"
								onClick={() => confirming ? void move(offer) : setConfirm(offer.id)}>
								{confirming ? t("work.row.move") :
									result && !single ? t("work.limit.other", { count: offer.limit.count, target: offer.target }) :
									t(single ? "work.limit.moveOne" : "work.limit.moveMany", { target: offer.target })}
							</Button>
						)}
						{confirming ? (
							<Button size="xs" variant="ghost" disabled={!!moving} onClick={() => setConfirm(undefined)}>
								{t("common.cancel")}
							</Button>
						) : (
							<IconButton title={t("common.close")} showTooltip={false} onClick={() => {
								if (offer) dismissOffer([...dismissed, offer.id]);
								setResult(undefined);
							}}>
								<X />
							</IconButton>
						)}
					</div>
				</div>
			</Banner>
		);
	}
	return <ProactiveBanner />;
}

function ProactiveBanner() {
	const state = useWorkRecoveryRisks();
	if (!state.risks.length) return null;
	const warnings = state.risks.filter((risk) => risk.reason !== "no_healthy_target");
	return (
		<>
			{warnings.length > 0 && <Banner><ConfigurationWarning {...state} risks={warnings} /></Banner>}
			{state.risks.map((risk) => risk.reason === "no_healthy_target" && (
				<LoginRecovery
					key={JSON.stringify([risk.id, risk.agents.map((agent) => agent.id).sort(), risk.planned])}
					risk={risk}
				/>
			))}
		</>
	);
}

function LoginRecovery({ risk }: { risk: AccountRecoveryRisk }) {
	const [closed, setClosed] = useState(false);
	if (closed) return null;
	const { agents, planned } = risk;
	const login = {
		server: risk.backendName,
		provider: PROVIDERS[risk.provider].label,
		login: risk.loginName,
	};
	return (
		<Banner>
			<div className="flex min-w-0 items-center gap-2">
				<div className="flex min-w-0 flex-1 flex-col gap-1">
					{agents.length > 0 && (
						<div className="flex min-w-0 items-center gap-2">
							<TriangleAlert aria-hidden="true" className="size-3.5 shrink-0 text-status-warn" />
							<span className="min-w-0 text-foreground [overflow-wrap:anywhere]">
								{t(agents.length === 1 ? "work.recoveryRisk.stoppedOne" : "work.recoveryRisk.stoppedMany", {
									...login, count: agents.length, names: formatAgents(agents),
								})}
							</span>
						</div>
					)}
					{planned.length > 0 && (
						<p className="min-w-0 text-muted-foreground [overflow-wrap:anywhere]">
							{t(planned.length === 1 ? "work.recoveryRisk.plannedOne" : "work.recoveryRisk.plannedMany", {
								...login, count: planned.length, time: clockTimeLabel(planned[0].atMs, currentLang()),
							})}
						</p>
					)}
				</div>
				<IconButton title={t("common.close")} showTooltip={false} onClick={() => setClosed(true)}>
					<X />
				</IconButton>
			</div>
		</Banner>
	);
}

function ConfigurationWarning({
	risks, busyId, error, quickEnable, dismiss, openSettings,
}: ReturnType<typeof useWorkRecoveryRisks>) {
	const primary = risks[0];
	const nowSec = Date.now() / 1000;
	const reset = primary.resetsAtMs
		? usageDurationLabel(fmtReset(primary.resetsAtMs / 1000, nowSec))
		: null;
	const windowLabel =
		primary.window === "weekly"
			? t("usage.window.weekly")
			: t("usage.window.fiveHour");
	const details = {
		server: primary.backendName,
		provider: PROVIDERS[primary.provider].label,
		login: primary.loginName,
		window: windowLabel,
		pct: Math.round(primary.usedPercent),
		count: primary.agents.length,
		names: formatAgents(primary.agents),
	};
	const message = reset
		? t("work.recoveryRisk.messageWithReset", { ...details, reset: t("usage.reset.inlineShort", { reset }) })
		: t("work.recoveryRisk.message", details);
	const busy = busyId === primary.id;
	const singleAlternative =
		primary.canQuickEnable && primary.alternatives.length === 1
			? primary.alternatives[0]
			: undefined;
	const remaining = risks.length - 1;

	return (
		<>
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
		</>
	);
}

function Banner({ children }: { children: React.ReactNode }) {
	return (
		<div
			role="status"
			data-slot="work-recovery-risk-banner"
			className="flex shrink-0 flex-col gap-1 border-b border-glass-hairline bg-surface-subtle/60 px-3.5 py-2 text-xs"
		>
			{children}
		</div>
	);
}
