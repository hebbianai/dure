import { useState } from "react";

import { Alert } from "@/components/ui/alert";
import { DureLoader } from "@/components/ui/dure-loader";
import { ShortcutKeys } from "@/components/ui/kbd";
import { WholeWords } from "@/components/ui/whole-words";
import {
	type QuickDispatchStart,
	quickDispatchFailures,
	quickDispatchStarts,
} from "@/lib/agents/quickDispatch/quickDispatchNotice";
import { type StartDownload, useStartDownloads } from "@/lib/agents/quickDispatch/startWait";
import { useQuickDispatchIntents } from "@/lib/agents/quickDispatch/useQuickDispatchIntents";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";

import { useQuickDispatchNoticeContext } from "./useQuickDispatch";

/** The words of one start under way, by whether it makes a worktree and
 *  whether it goes to another computer. */
function startingText({ worktree }: QuickDispatchStart, host: string | null): string {
	if (host === null) {
		return t(worktree ? "agents.quickDispatch.progress.spawning" : "agents.quickDispatch.progress.starting");
	}
	return t(
		worktree ? "agents.quickDispatch.progress.spawningOn" : "agents.quickDispatch.progress.startingOn",
		{ host },
	);
}

const CARD = "max-w-96";
const megabytes = (bytes: number) => Math.round(bytes / 1024 ** 2);
/** Only the close button takes clicks: the line can stand for minutes, and what
 *  is under it stays usable. */
const CLOSE_ONLY = "[&_button]:pointer-events-auto";

/** What a start may wait for, or what it downloads now. The numbers move on
 *  screen only: a screen reader hears that a download began, and its end with
 *  the start's. */
function StartDetail({ start, download }: { start: QuickDispatchStart; download?: StartDownload }) {
	if (download) {
		const { receivedBytes, totalBytes } = download;
		return (
			<span className="block text-muted-foreground">
				<WholeWords
					text={t(
						start.host === null
							? "agents.quickDispatch.progress.downloadingClaude"
							: "agents.quickDispatch.progress.downloadingClaudeThere",
					)}
				/>
				{totalBytes !== undefined && (
					<span aria-hidden className="block tabular-nums">
						{t("agents.quickDispatch.progress.downloaded", {
							received: megabytes(receivedBytes),
							total: megabytes(totalBytes),
						})}
					</span>
				)}
			</span>
		);
	}
	if (!start.mayDownloadClaude) return null;
	return (
		<span className="block text-muted-foreground">
			<WholeWords
				text={t(
					start.host === null
						? "agents.quickDispatch.progress.firstClaudeChat"
						: "agents.quickDispatch.progress.firstClaudeChatThere",
				)}
			/>
		</span>
	);
}


/** The line at the top of the content about agents that New agent is starting.
 *  It stands from the request until the agent is there or the start has
 *  failed, in every window and after a reload too, because it only reads the
 *  journal. Closed, it stays closed for those starts in this window; the agent
 *  list goes on saying it (`WorkStarts`). A failure says its reason and stays
 *  until it is closed or New agent, which has it too, is opened. */
export function QuickDispatchNotices({ dialogOpen }: { dialogOpen: boolean }) {
	const { intents, nowMs } = useQuickDispatchIntents();
	const { claudeChat, hostName } = useQuickDispatchNoticeContext();
	const downloads = useStartDownloads();
	const newAgentKeys = useShortcutKeys("quick-dispatch");
	const [openedAtMs] = useState(() => Date.now());
	const [closedStarts, setClosedStarts] = useState<ReadonlySet<string>>(() => new Set());
	const [closedFailures, setClosedFailures] = useState<ReadonlySet<string>>(() => new Set());

	const starts = quickDispatchStarts(intents, { nowMs, claudeChat }).filter(
		({ intentId }) => !closedStarts.has(intentId),
	);
	const failures = quickDispatchFailures(intents, openedAtMs).filter(({ key }) => !closedFailures.has(key));

	// New agent shows the failures that are there when it opens. One that comes
	// while it is open may be missed behind it, so its line stays.
	const [dialogWasOpen, setDialogWasOpen] = useState(dialogOpen);
	if (dialogOpen !== dialogWasOpen) {
		setDialogWasOpen(dialogOpen);
		if (dialogOpen) setClosedFailures((keys) => new Set([...keys, ...failures.map(({ key }) => key)]));
	}

	if (starts.length + failures.length === 0) return null;
	const only = starts.length === 1 ? starts[0] : null;
	return (
		// Below every dialog (z-50): a click on it must not count as one outside.
		<div className="pointer-events-none absolute inset-x-4 top-4 z-40 flex flex-col items-center gap-2">
			{failures.map(({ key, message, retry }) => (
				<Alert
					key={key}
					surface="toast"
					tone="destructive"
					role="status"
					className={`${CARD} pointer-events-auto`}
					dismiss={{
						label: t("agents.quickDispatch.dismissFailure"),
						onClick: () => setClosedFailures((keys) => new Set(keys).add(key)),
					}}
				>
					<span>
						<WholeWords text={message} />
					</span>
					{retry && (
						<span className="flex flex-wrap items-center gap-1.5 text-muted-foreground">
							{t("agents.quickDispatch.failedRetryHint")}
							{newAgentKeys.length > 0 && (
								<span className="flex items-center gap-0.5">
									<ShortcutKeys keys={[newAgentKeys]} size="sm" />
								</span>
							)}
						</span>
					)}
				</Alert>
			))}
			{starts.length > 0 && (
				<Alert
					surface="toast"
					tone="neutral"
					role="status"
					className={`${CARD} ${CLOSE_ONLY}`}
					dismiss={{
						label: t("common.close"),
						onClick: () =>
							setClosedStarts((ids) => new Set([...ids, ...starts.map(({ intentId }) => intentId)])),
					}}
				>
					<span className="flex items-start gap-2">
						<DureLoader decorative className="shrink-0 text-muted-foreground" />
						<span className="min-w-0">
							<WholeWords
								text={
									only
										? startingText(only, hostName(only.host))
										: t("agents.quickDispatch.progress.startingMany", { count: starts.length })
								}
							/>
							{only && <StartDetail start={only} download={downloads.get(only.intentId)} />}
						</span>
					</span>
				</Alert>
			)}
		</div>
	);
}
