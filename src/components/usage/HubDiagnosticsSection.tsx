import { t } from "@/lib/i18n";
import type { HubDiagnosticsReport } from "@/lib/ipc/dureHubDiagnostics";
import { observedIdleDuration } from "@/lib/usage/agentIdleDiagnostics";
import {
	hubDiagnosticsStateLabel,
	hubExitSummary,
	hubLaunchReasonLabel,
	hubPanicSummaryLine,
} from "@/lib/usage/hubDiagnostics";

export type HubDiagnosticsReadState =
	| { kind: "loading" }
	| { kind: "failed"; detail: string }
	| { kind: "ready"; report: HubDiagnosticsReport };

/** Read-only summary of the local backend hub's current uptime and previous
 * exit record, shown inside the desktop diagnostics dialog (#327). */
export function HubDiagnosticsSection({
	read,
}: {
	read: HubDiagnosticsReadState;
}) {
	if (read.kind === "loading") return null;
	if (read.kind === "failed") {
		return (
			<section className="space-y-1 border-b border-border pb-3 text-xs">
				<p className="font-medium text-foreground">
					{t("usage.hubDiagnostics.title")}
				</p>
				<p className="text-muted-foreground">
					{t("usage.hubDiagnostics.loadFailed")}
				</p>
			</section>
		);
	}
	const { report } = read;
	const { current, lastExit } = report;
	const exitPanic = lastExit?.lastPanic
		? hubPanicSummaryLine(lastExit.lastPanic)
		: null;
	const exitTimeMs = lastExit?.recordedAtMs ?? lastExit?.lastAliveAtMs ?? null;
	const exitTimeLabel =
		lastExit?.recordedAtMs !== null
			? t("usage.hubDiagnostics.recordedAt")
			: t("usage.hubDiagnostics.lastAliveAt");

	return (
		<section
			aria-label={t("usage.hubDiagnostics.title")}
			className="space-y-1.5 border-b border-border pb-3 text-xs"
		>
			<div className="flex flex-wrap items-center justify-between gap-2">
				<p className="font-medium text-foreground">
					{t("usage.hubDiagnostics.title")}
				</p>
				<span className="text-muted-foreground">
					{hubDiagnosticsStateLabel(report.state)}
				</span>
			</div>
			{current && (
				<div className="space-y-0.5 text-muted-foreground">
					<p>
						{t("usage.hubDiagnostics.uptime")}{" "}
						<span className="font-mono text-foreground">
							{observedIdleDuration(current.uptimeMs)}
						</span>{" "}
						<span className="font-mono">(PID {current.processId})</span>
					</p>
					<p>
						{t("usage.hubDiagnostics.startedAt")}{" "}
						<span className="font-mono">
							{new Date(current.startedAtMs).toLocaleString()}
						</span>{" "}
						· {t("usage.hubDiagnostics.launchReason")}{" "}
						<span>{hubLaunchReasonLabel(current.launchReason)}</span>
					</p>
				</div>
			)}
			<div className="space-y-0.5 text-muted-foreground">
				<p>
					{t("usage.hubDiagnostics.lastExit")}{" "}
					<span className={lastExit ? "text-foreground" : undefined}>
						{lastExit
							? hubExitSummary(lastExit)
							: t("usage.hubDiagnostics.lastExitNone")}
					</span>
				</p>
				{lastExit && exitTimeMs !== null && (
					<p>
						{exitTimeLabel}{" "}
						<span className="font-mono">
							{new Date(exitTimeMs).toLocaleString()}
						</span>
					</p>
				)}
				{exitPanic && (
					<p className="break-words">
						{t("usage.hubDiagnostics.panicDetail")}{" "}
						<span className="font-mono">{exitPanic}</span>
					</p>
				)}
			</div>
		</section>
	);
}
