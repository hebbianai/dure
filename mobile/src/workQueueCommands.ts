/** The phone's closed queue requests (`agent_spawn.queue.v1`), through its paired hub only. */
import { invoke } from "./invokeCommand";
import type { NewAnswer } from "./newAgent";

export const workQueueCommands = {
	hubAgentSpawnQueueList: (hubId: string, input: { schemaVersion: 1 }) =>
		invoke<NewAnswer<unknown>>("hub_agent_spawn_queue_list", { id: hubId, input }),
	hubAgentSpawnQueueGet: (hubId: string, input: { schemaVersion: 1; queueId: string }) =>
		invoke<NewAnswer<unknown>>("hub_agent_spawn_queue_get", { id: hubId, input }),
	hubAgentSpawnQueueStartNow: (hubId: string, input: { schemaVersion: 1; queueId: string }) =>
		invoke<NewAnswer<unknown>>("hub_agent_spawn_queue_start_now", { id: hubId, input }),
	hubAgentSpawnQueueReorder: (
		hubId: string,
		input: { schemaVersion: 1; queueId: string; move: "up" | "first" },
	) => invoke<NewAnswer<unknown>>("hub_agent_spawn_queue_reorder", { id: hubId, input }),
	hubAgentSpawnQueueRemove: (hubId: string, input: { schemaVersion: 1; queueId: string }) =>
		invoke<NewAnswer<unknown>>("hub_agent_spawn_queue_remove", { id: hubId, input }),
	hubAgentSpawnQueueUndo: (
		hubId: string,
		input: { schemaVersion: 1; idempotencyKey: string; undoToken: string },
	) => invoke<NewAnswer<unknown>>("hub_agent_spawn_queue_undo", { id: hubId, input }),
};
