import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { conversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { Agent, AgentActivity } from "@/types";

/** Like projects.reader, accept local agents across projects, including those at rest. */
export function readerChoices(
	agents: readonly Agent[],
	titles: readonly (string | undefined)[],
	states: Readonly<Record<string, AgentDisplayState | undefined>>,
	activity: Readonly<Record<string, AgentActivity | undefined>>,
	ended: ReadonlySet<string>,
) {
	const platform = detectDesktopPlatform();
	if (platform !== "linux" && platform !== "macos") return [];
	const choices = agents.flatMap((agent, index) => {
		const { id } = agent;
		if (ended.has(id) || agentManagerBackendProfileId(agent) !== LOCAL_BACKEND_PROFILE ||
			(states[id] ?? activity[id]) === "exited" || conversationPlace(id) === "cloud") return [];
		return [{ id, name: titles[index] ?? agent.displayName ?? agent.name }];
	});
	const counts = new Map<string, number>();
	for (const { name } of choices) counts.set(name, (counts.get(name) ?? 0) + 1);
	return choices.map(({ id, name }) => ({
		id, label: counts.get(name) === 1 ? name : `${name} · ${id}`,
	}));
}
