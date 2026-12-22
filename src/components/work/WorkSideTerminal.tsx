import { Folder, Laptop, Server, Square, SquareTerminal } from "lucide-react";
import { TerminalView } from "@/components/terminal/TerminalView";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { useWorkSideTerminal } from "@/components/work/useWorkSideTerminal";
import { t } from "@/lib/i18n";
import type { WorkPersonalTerminalTarget } from "@/lib/work/workPersonalTerminal";

/** Header action for the Work side panel's personal Terminal tab (#3327):
 * explicitly ends only the person's personal shell without touching the agent. */
export function WorkSideTerminalActions({
	rowKey,
	agentSessionId,
	target,
}: {
	readonly rowKey: string;
	readonly agentSessionId: string;
	readonly target?: WorkPersonalTerminalTarget;
}) {
	const { record, creating, ending, onEnd } = useWorkSideTerminal({
		rowKey,
		agentSessionId,
		target,
	});
	if (!record && !creating) return null;
	return (
		<IconButton
			data-slot="work-personal-terminal-end"
			title={t("work.side.terminal.end")}
			disabled={ending}
			onClick={onEnd}
		>
			<Square className="size-3.5" />
		</IconButton>
	);
}

/** Personal shell beside a Work conversation (#3327): runs in the agent's
 * current checkout on its computer in a separate managed/standalone session,
 * reusing `TerminalView` without ever touching the agent's own session. */
export function WorkSideTerminal({
	rowKey,
	agentSessionId,
	target,
}: {
	readonly rowKey: string;
	readonly agentSessionId: string;
	readonly target?: WorkPersonalTerminalTarget;
}) {
	const {
		record,
		creating,
		ending,
		error,
		computerName,
		source,
		cwd,
		routeUnavailable,
		canOpen,
		attachRecovery,
		onOpen,
		onWorkingDirectory,
	} = useWorkSideTerminal({
		rowKey,
		agentSessionId,
		target,
	});

	return (
		<div
			data-slot="work-side-terminal"
			className="flex min-h-0 flex-1 flex-col overflow-hidden"
		>
			{(computerName || cwd) && (
				<div
					data-slot="work-side-terminal-context"
					className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-glass-hairline px-3 py-1.5 text-meta text-muted-foreground"
				>
					{computerName && (
						<span
							className="inline-flex min-w-0 items-center gap-1.5"
							title={`${t("work.side.terminal.computerLabel")}: ${computerName}`}
						>
							{source === "ssh" ? (
								<Server aria-hidden="true" className="size-3 shrink-0" />
							) : (
								<Laptop aria-hidden="true" className="size-3 shrink-0" />
							)}
							<span className="truncate font-medium text-foreground">
								{computerName}
							</span>
						</span>
					)}
					{cwd && (
						<span
							className="inline-flex min-w-0 flex-1 items-center gap-1.5"
							title={`${t("work.side.terminal.folderLabel")}: ${cwd}`}
						>
							<Folder aria-hidden="true" className="size-3 shrink-0" />
							<span className="truncate font-mono text-[11px]">{cwd}</span>
						</span>
					)}
				</div>
			)}

			{routeUnavailable && record && (
				<div
					data-slot="work-side-terminal-route-notice"
					className="shrink-0 border-b border-glass-hairline bg-muted/40 px-3 py-2 text-meta text-muted-foreground"
				>
					{t("work.side.terminal.serverUnavailable", {
						computer: record.computerName,
					})}
				</div>
			)}

			{record ? (
				<div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
					<TerminalView
						key={record.sessionId}
						sessionId={record.sessionId}
						surfaceId={record.ownerId}
						kind="pty"
						binding={record.binding}
						runtimeWorkingDirectory={record.cwd}
						recoverDetachedAttach
						attachRecovery={attachRecovery}
						onWorkingDirectory={onWorkingDirectory}
					/>
				</div>
			) : creating ? (
				<div
					data-slot="work-side-terminal-starting"
					className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-4 text-center text-xs text-muted-foreground"
				>
					<SquareTerminal aria-hidden="true" className="size-5 opacity-70" />
					<p className="m-0">{t("work.side.terminal.starting")}</p>
				</div>
			) : error ? (
				<div
					data-slot="work-side-terminal-error"
					className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-4 text-center"
				>
					<p className="m-0 max-w-xs text-xs text-muted-foreground">{error}</p>
					{canOpen && (
						<Button size="sm" variant="outline" onClick={onOpen}>
							{t("work.side.terminal.tryAgain")}
						</Button>
					)}
				</div>
			) : (
				<div
					data-slot="work-side-terminal-empty"
					className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-4 text-center"
				>
					<p className="m-0 max-w-xs text-xs text-muted-foreground">
						{routeUnavailable && computerName
							? t("work.side.terminal.serverUnavailable", {
									computer: computerName,
								})
							: target
								? t("work.side.terminal.ended")
								: t("work.side.terminal.noCheckout")}
					</p>
					{canOpen && (
						<Button size="sm" variant="outline" disabled={ending} onClick={onOpen}>
							<SquareTerminal aria-hidden="true" className="size-3.5" />
							{t("work.side.terminal.open")}
						</Button>
					)}
				</div>
			)}
		</div>
	);
}
