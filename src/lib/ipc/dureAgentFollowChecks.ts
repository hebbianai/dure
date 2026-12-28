import type { Agent } from "@/types";
import { createAgentSwitchClient } from "./dureAgentSwitch";
import { dureBackendRefused, type DureBackendInvoke } from "./dureBackend";
import { type DureBackendRouteAuthorityV1, sameDureBackendRouteAuthority } from "./dureBackendRoute";
import { readAgentRun, readRunLaunch } from "./dureRunLaunch";

// Only enabling can reveal a default branch learned by the observer. Remember
// that refusal just for this agent record and backend generation.
const noBranch = new WeakMap<Agent, DureBackendRouteAuthorityV1>();

export function createAgentFollowChecksClient(profileId: string, invokeCommand?: DureBackendInvoke) {
	const client = createAgentSwitchClient(profileId, invokeCommand, {
		get: "agent_runtime.follow_checks.get",
		set: "agent_runtime.follow_checks.set",
		field: "followChecks",
		code: "agent_follow_checks",
		answer: (followChecks, routeAuthority) => ({ followChecks, routeAuthority }),
	});
	return {
		async get(agent: Agent) {
			const choice = await client.get(agent.id);
			if (choice.followChecks) return choice;
			const authority = choice.routeAuthority;
			const refused = noBranch.get(agent);
			if (refused && sameDureBackendRouteAuthority(refused, authority)) return undefined;
			// GET only reports the switch. A shared workspace can display a
			// branch borrowed from another agent, so check the actual Run.
			const run = agent.canonicalSpawn?.backendProfileId === profileId
				? agent.canonicalSpawn
				: await readAgentRun(agent.id, authority);
			if (!run) return undefined;
			const { worktree } = await readRunLaunch(authority, agent.id, run.operationId);
			if (worktree.kind !== "dedicated" && worktree.kind !== "existing_checkout") return undefined;
			return worktree.branch && worktree.branch !== "(detached)" ? choice : undefined;
		},
		async set(agent: Agent, on: boolean, authority: DureBackendRouteAuthorityV1) {
			try {
				return await client.set(agent.id, on, authority);
			} catch (error) {
				if (dureBackendRefused(error, "agent_follow_checks_no_branch")) noBranch.set(agent, authority);
				throw error;
			}
		},
	};
}
