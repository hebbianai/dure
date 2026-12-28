import type { Agent } from "@/types";
import { createAgentSwitchClient } from "./dureAgentSwitch";
import { dureBackendRefused, type DureBackendInvoke } from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";
import { readAgentRun, readRunLaunch } from "./dureRunLaunch";

// Only enabling can reveal a default branch learned by the observer.
const noBranch = new Map<string, { branch: string; backend: DureBackendRouteAuthorityV1["backend"] }>();

export function createAgentFollowChecksClient(profileId: string, invokeCommand?: DureBackendInvoke) {
	const key = (id: string) => `${profileId}\n${id}`;
	const client = createAgentSwitchClient(profileId, invokeCommand, {
		get: "agent_runtime.follow_checks.get",
		set: "agent_runtime.follow_checks.set",
		field: "followChecks",
		code: "agent_follow_checks",
		answer: (followChecks, routeAuthority, result) => ({ followChecks, routeAuthority, canFollow: result.canFollow }),
	});
	return {
		async get(agent: Agent) {
			const { id, branch } = agent;
			const choice = await client.get(id);
			const authority = choice.routeAuthority;
			if (typeof choice.canFollow === "boolean") {
				return choice.followChecks || choice.canFollow ? choice : undefined;
			}
			// Older backends only report the switch.
			const refused = noBranch.get(key(id));
			if (refused) {
				const { backend } = authority;
				if (!choice.followChecks && refused.branch === branch &&
					refused.backend.id === backend.id && refused.backend.generation === backend.generation) return undefined;
				noBranch.delete(key(id));
			}
			if (choice.followChecks) return choice;
			if (!branch || branch === "(detached)") return undefined;
			// GET only reports the switch. A shared workspace can display a
			// branch borrowed from another agent, so check the actual Run.
			const run = agent.canonicalSpawn?.backendProfileId === profileId
				? agent.canonicalSpawn
				: await readAgentRun(id, authority);
			if (!run) return undefined;
			const { worktree } = await readRunLaunch(authority, id, run.operationId);
			if (worktree.kind !== "dedicated" && worktree.kind !== "existing_checkout") return undefined;
			return worktree.branch && worktree.branch !== "(detached)" ? choice : undefined;
		},
		async set(agent: Agent, on: boolean, authority: DureBackendRouteAuthorityV1) {
			try {
				await client.set(agent.id, on, authority);
				return "saved";
			} catch (error) {
				if (!dureBackendRefused(error, "agent_follow_checks_no_branch")) throw error;
				noBranch.set(key(agent.id), { branch: agent.branch, backend: authority.backend });
				return "no_branch";
			}
		},
	};
}
