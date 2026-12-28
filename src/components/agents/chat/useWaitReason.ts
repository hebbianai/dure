import { useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { readAgentRuntimeHold } from "@/lib/ipc/dureAgentRuntimeHold";
import type { Agent } from "@/types";

/** No event says that the reason changed, so it is read again this often
 * while it shows. */
const REREAD_MS = 30_000;

/** Why `agent`'s `changeId` still waits, as its backend says it now: work can
 * end and leave typed text that holds the change instead. None before the
 * first answer, or where the backend can't say. Read in a hidden window only
 * for a surface elsewhere (`unseen`). */
export function useWaitReason(agent: Agent, changeId: string | undefined, unseen: boolean): string | undefined {
	const visible = useDocumentVisible() || unseen;
	const profile = agentBackendProfileId(agent);
	const [held, setHeld] = useState<{ changeId: string; reason: string | undefined }>();
	useEffect(() => {
		if (changeId === undefined || !visible) return;
		let current = true;
		const read = () =>
			void readAgentRuntimeHold(profile, agent.id).then(
				(reason) => {
					if (current) setHeld({ changeId, reason });
				},
				() => {
					if (current) setHeld(undefined);
				},
			);
		read();
		const timer = setInterval(read, REREAD_MS);
		return () => {
			current = false;
			clearInterval(timer);
		};
	}, [profile, agent.id, changeId, visible]);
	return held?.changeId === changeId ? held?.reason : undefined;
}
