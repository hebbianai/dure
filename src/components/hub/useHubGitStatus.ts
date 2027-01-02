/**
 * Answering a phone that asked what a session changed.
 *
 * The mapping and the failure sentences live in [`answerHubGitStatus`]; the
 * table of sessions lives in [`useHubSessionLocations`], shared with every
 * other hub round trip that has to resolve one. This hook supplies only what
 * needs a running window: the `agent_diff_stat` command and its siblings.
 *
 * # Only the main window
 *
 * Every window hears the event. If each answered, the round trip would settle
 * on whichever reply arrived first and the rest would be discarded — harmless
 * but wasteful, and it would run `git diff` several times per press. Scoped the
 * from every window, so this hook scopes delivery to main before applying it.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import type { HubSessionLocations } from "@/components/hub/useHubSessionLocations";
import {
	type HubGitStatusDispatch,
	answerHubGitStatus,
} from "@/lib/hub/gitStatusBridge";
import { gitStatus } from "@/lib/ipc/git";
import { agentDiffStat, agentScmWrite } from "@/lib/ipc/diffReview";
import { hubGitStatusResult, hubRemoteGitStatus } from "@/lib/ipc/system";
import { isMainWindow } from "@/lib/workspace/window/windows";

export function useHubGitStatus(current: HubSessionLocations): void {
	useEffect(() => {
		if (!isMainWindow()) return;
		let disposed = false;
		const pending = listen<HubGitStatusDispatch>("hub://git-status", (event) => {
			void answerHubGitStatus(event.payload, {
				locate: (sessionId) => current.current.get(sessionId),
				status: (worktreePath) => gitStatus(worktreePath),
				diffStat: (worktreePath) => agentDiffStat(worktreePath),
				write: (worktreePath, action) => agentScmWrite(worktreePath, action),
				remoteStatus: hubRemoteGitStatus,
				report: hubGitStatusResult,
			});
		});
		void pending.then((unlisten) => {
			if (disposed) unlisten();
		});
		return () => {
			disposed = true;
			void pending.then((unlisten) => unlisten());
		};
	}, [current]);
}
