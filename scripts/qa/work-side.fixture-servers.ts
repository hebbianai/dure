// The Team scenes of work-side.fixture.tsx across computers (#3557): a copy of
// the repository on a server, whose agents this computer lists under the lead
// (`team-servers`) or under nobody (`team-unmanaged`, `team-unmanaged-one`).
import type { Agent, Project, SshHostConfig } from "@/types";

const REPOSITORY = "github.com/hebbianai/dure";
const HOST_ID = "host-build";

const serverProject: Project = {
	id: "proj-dure-server",
	name: "dure",
	kind: "ssh",
	sshHostId: HOST_ID,
	path: "/srv/dure",
	isRepo: true,
	repositoryKey: REPOSITORY,
};

const buildBox: SshHostConfig = {
	id: HOST_ID,
	name: "build-box",
	host: "build.example.com",
	port: 22,
	user: "dev",
	auth: "auto",
};

/** `agent` as the server's backend runs it, under `managerId` when a person
 * put it there. */
function onServer(agent: Agent, managerId?: string): Agent {
	return {
		...agent,
		projectId: serverProject.id,
		sessionKind: "ssh",
		worktreePath: `${serverProject.path}/.worktrees/${agent.name}`,
		runParent: undefined,
		...(managerId ? { managerChoice: { agentId: managerId } } : {}),
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "build-backend",
			backendProfileId: "build-backend",
			sessionId: agent.sessionId,
			workspaceId: "workspace-dure-server",
			createIdempotencyKey: `create-${agent.id}`,
			commandBridgeNonce: `nonce-${agent.id}`,
		},
	};
}

/** `agent` as this computer's backend runs it. */
function onThisComputer(agent: Agent): Agent {
	return {
		...agent,
		runtimeBinding: {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			backendProfileId: "local",
			sessionId: agent.sessionId,
			workspaceId: "workspace-dure",
		},
	};
}

/** What the app's store holds for `scene`, the lead first: undefined for a
 * scene on one computer. `there` are the lead's agents the scenes move to the
 * server. */
export function teamAcrossComputers(
	scene: string,
	{
		project,
		lead,
		here,
		there,
		finished,
	}: {
		project: Project;
		lead: Agent;
		here: readonly Agent[];
		there: readonly Agent[];
		finished: readonly Agent[];
	},
):
	| { projects: Project[]; sshHosts: SshHostConfig[]; agents: Agent[] }
	| undefined {
	const team: Readonly<Record<string, readonly Agent[]>> = {
		"team-servers": [
			...here,
			...there.map((agent) => onServer(agent, lead.id)),
			...finished,
		],
		"team-unmanaged": there.map((agent) => onServer(agent)),
		"team-unmanaged-one": there.slice(0, 1).map((agent) => onServer(agent)),
	};
	const agents = team[scene];
	return (
		agents && {
			projects: [{ ...project, repositoryKey: REPOSITORY }, serverProject],
			sshHosts: [buildBox],
			agents: [onThisComputer(lead), ...agents],
		}
	);
}
