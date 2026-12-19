import { useEffect, useState } from "react";

import { Alert } from "@/components/ui/alert";
import { DureLoader } from "@/components/ui/dure-loader";
import { ShortcutKeys } from "@/components/ui/kbd";
import { WholeWords } from "@/components/ui/whole-words";
import {
	newestStart,
	quickDispatchNotices,
	SLOW_START_MS,
} from "@/lib/agents/quickDispatch/quickDispatchNotice";
import { useQuickDispatchIntents } from "@/lib/agents/quickDispatch/useQuickDispatchIntents";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";

import { useQuickDispatchNoticeContext } from "./useQuickDispatch";

/** The words of a start that is under way, by whether it makes a worktree and
 *  whether it goes to another computer. */
function startingText(worktree: boolean, host: string | null): string {
	if (host === null) {
		return t(worktree ? "agents.quickDispatch.progress.spawning" : "agents.quickDispatch.progress.starting");
	}
	return t(
		worktree ? "agents.quickDispatch.progress.spawningOn" : "agents.quickDispatch.progress.startingOn",
		{ host },
	);
}

/** The line at the window's top about agents that New agent is starting. It
 *  stands from the request until the agent is there or the start has failed,
 *  in every window and after a reload too, because it only reads the journal.
 *  A failure says its reason and stays until it is closed or New agent, which
 *  has it too, is opened. */
export function QuickDispatchNotices({ dialogOpen }: { dialogOpen: boolean }) {
	const intents = useQuickDispatchIntents();
	const { claudeChat, hostName } = useQuickDispatchNoticeContext();
	const newAgentKeys = useShortcutKeys("quick-dispatch");
	const [openedAtMs] = useState(() => Date.now());
	const [nowMs, setNowMs] = useState(openedAtMs);
	const [hidden, setHidden] = useState<ReadonlySet<string>>(() => new Set());
	const notices = quickDispatchNotices(intents, { nowMs, openedAtMs, hidden, claudeChat });

	const startedAtMs = newestStart(intents)?.createdAtMs;
	useEffect(() => {
		if (startedAtMs === undefined) return;
		const left = startedAtMs + SLOW_START_MS - Date.now();
		const timer = setTimeout(() => setNowMs(Date.now()), Math.max(0, left));
		return () => clearTimeout(timer);
	}, [startedAtMs]);

	const failedId = notices.find(({ kind }) => kind === "failed")?.intentId;
	useEffect(() => {
		if (dialogOpen && failedId !== undefined) setHidden((ids) => new Set(ids).add(failedId));
	}, [dialogOpen, failedId]);

	if (notices.length === 0) return null;
	return (
		<div className="pointer-events-none fixed inset-x-4 top-4 z-[110] flex flex-col items-center gap-2">
			{notices.map((notice) =>
				notice.kind === "starting" ? (
					<Alert
						key={notice.intentId}
						surface="toast"
						tone="neutral"
						role="status"
						className="max-w-lg"
					>
						<span className="flex items-start gap-2">
							<DureLoader decorative className="shrink-0 text-muted-foreground" />
							<span className="min-w-0">
								<WholeWords text={startingText(notice.worktree, hostName(notice.hostId))} />
								{notice.mayDownloadClaude && (
									<span className="block text-muted-foreground">
										<WholeWords
											text={t(
												notice.hostId === null
													? "agents.quickDispatch.progress.firstClaudeChat"
													: "agents.quickDispatch.progress.firstClaudeChatThere",
											)}
										/>
									</span>
								)}
							</span>
						</span>
					</Alert>
				) : (
					<Alert
						key={notice.intentId}
						surface="toast"
						tone="destructive"
						role="status"
						className="pointer-events-auto max-w-lg"
						dismiss={{
							label: t("agents.quickDispatch.dismissFailure"),
							onClick: () => setHidden((ids) => new Set(ids).add(notice.intentId)),
						}}
					>
						<span>
							<WholeWords text={notice.message} />
						</span>
						{notice.retry && (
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
				),
			)}
		</div>
	);
}
