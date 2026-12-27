import { useEffect, useState } from "react";
import {
	BACKGROUND_WORK_REFRESH_MS,
	type BackgroundWorkSession,
	backgroundWorkSession,
} from "@/lib/agents/chat/backgroundWork";
import {
	type BackgroundWorkList,
	readAgentBackgroundWork,
} from "@/lib/ipc/conversations";
import { useStore } from "@/store";

/** The background work of an agent's own managed session, as the desktop
 * decides it behind the Host's facts: read while the Host reports the agent
 * working (`active`), and again on the refresh interval, one read at a time.
 * Null with no session, while idle, before the first read and after a failed
 * one, so a view shows nothing it cannot back. */
export function useAgentBackgroundWork(
	session: BackgroundWorkSession | null,
	active: boolean,
): BackgroundWorkList | null {
	const [list, setList] = useState<BackgroundWorkList | null>(null);
	const workspaceId = session?.workspaceId;
	const sessionId = session?.sessionId;

	useEffect(() => {
		setList(null);
		if (!active || !workspaceId || !sessionId) return;
		let cancelled = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const read = () => {
			readAgentBackgroundWork(workspaceId, sessionId)
				.then(
					(next) => {
						if (!cancelled) setList(next);
					},
					() => {
						if (!cancelled) setList(null);
					},
				)
				.finally(() => {
					if (!cancelled) timer = setTimeout(read, BACKGROUND_WORK_REFRESH_MS);
				});
		};
		read();
		return () => {
			cancelled = true;
			if (timer !== undefined) clearTimeout(timer);
		};
	}, [active, workspaceId, sessionId]);

	return active ? list : null;
}

/** The same for the agent `agentId`, also while it rests: its turn ended,
 * and work it left running may still hold a change that waits (#2961). */
export function useBackgroundWorkOfAgent(
	agentId: string,
): BackgroundWorkList | null {
	const binding = useStore(
		(s) => s.agents.find(({ id }) => id === agentId)?.runtimeBinding,
	);
	const session = backgroundWorkSession(binding);
	const running = useStore(
		(s) =>
			session !== null &&
			s.sessionAgentRuntimeState[session.sessionId]?.lifecycle === "running",
	);
	return useAgentBackgroundWork(session, running);
}
