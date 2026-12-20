// Which Dure each agent's Host runs, as the backend that owns the agent lists
// it (`sessions.list`, #2694). A backend is asked about its own agents'
// sessions, which it puts first and probes first, and its answer speaks only
// for them: every other row is dropped where it is read, and of an asked
// row only its session, workspace, Host build and liveness are kept. A list
// holds at most 128 rows, so more agents are asked about in batches.
//
// It reads at three moments only, since each read starts a Hmux process and
// probes Hosts on the backend's computer: at start, when a backend's release
// changes, and when the list opens; and once more at the backend watch's next
// pass after a read that failed. A failed read keeps the last answer.
import { create } from "zustand";
import { agentHostAsk, buildRelease } from "@/lib/agents/agentUpdate";
import {
	createDureBackendRequester,
	DureBackendRequestError,
	type DureBackendRequester,
} from "@/lib/ipc/dureBackend";
import { isBackendReleaseVersion } from "@/lib/ipc/dureBackendRelease";
import { asRecord } from "@/lib/payloadGuards";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import {
	MAX_SESSIONS_LIST_ITEMS,
	parseSessionsListResult,
	SESSION_QUERY_SCHEMA_VERSION,
} from "../../../cli/lib/contracts/sessions-list.mjs";

/** How long a backend may probe Hosts for one list: the asked sessions come
 * first, and one it had no time for comes back unprobed. */
const PROBE_BUDGET_MS = 5_000;

/** One agent's session, as its backend is asked about it. */
export interface AgentHostAsk {
	agentId: string;
	sessionId: string;
	workspaceId: string;
}

/** What a backend's list said of one asked session:
 * - `running`: a live Host on that Dure release;
 * - `stopped`: probed, and no live Host runs it;
 * - `unchecked`: not probed, not in the answer, or on a build that isn't a
 *   Dure release. */
export type AgentHostBuild =
	| { readonly kind: "running"; readonly release: string }
	| { readonly kind: "stopped" }
	| { readonly kind: "unchecked" };

/** What one read said of one agent, with the session it was asked about. */
interface AgentHostRead {
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly build: AgentHostBuild;
}

/** One backend's last answer, by agent. `failed`: its last read failed, and
 * `agents` is from the one before. */
export interface BackendHostReads {
	readonly agents: Readonly<Record<string, AgentHostRead>>;
	readonly failed: boolean;
}

/** Each backend's last answer, by backend profile. */
export const useAgentHostBuildStore = create<{
	backends: Readonly<Record<string, BackendHostReads>>;
}>(() => ({ backends: {} }));

const UNCHECKED: AgentHostBuild = { kind: "unchecked" };
const STOPPED: AgentHostBuild = { kind: "stopped" };
// A probe found no Host there to talk to.
const ENDED = new Set(["exited", "stale_transport", "incompatible_protocol"]);

const sessionKey = (workspaceId: string, sessionId: string) =>
	`${workspaceId}\u0000${sessionId}`;

/** A row's Host, kept as the one fact Update agents needs of it. */
function hostBuild(row: Record<string, unknown>): AgentHostBuild {
	if (row.health === "healthy") {
		const id = row.host_build_version;
		const release = typeof id === "string" ? buildRelease(id) : undefined;
		return isBackendReleaseVersion(release)
			? { kind: "running", release }
			: UNCHECKED;
	}
	return typeof row.health === "string" && ENDED.has(row.health)
		? STOPPED
		: UNCHECKED;
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"agent_host_build_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** What the backend behind `request` lists of each of `asked`'s sessions,
 * asked in batches of at most 128 sessions. Throws when a batch fails. */
export async function readBackendHostBuilds(
	asked: readonly AgentHostAsk[],
	request: DureBackendRequester,
): Promise<Record<string, AgentHostRead>> {
	const sessions = new Map<string, { sessionId: string; workspaceId: string }>();
	for (const { sessionId, workspaceId } of asked) {
		sessions.set(sessionKey(workspaceId, sessionId), { sessionId, workspaceId });
	}
	const listed = new Map<string, AgentHostBuild>();
	const unique = [...sessions.entries()];
	for (let start = 0; start < unique.length; start += MAX_SESSIONS_LIST_ITEMS) {
		const batch = new Map(unique.slice(start, start + MAX_SESSIONS_LIST_ITEMS));
		const response = await request("sessions.list", {
			schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
			probeBudgetMs: PROBE_BUDGET_MS,
			maxItems: MAX_SESSIONS_LIST_ITEMS,
			prioritized: [...batch.values()],
		});
		const parsed = parseSessionsListResult(response.result);
		if ("error" in parsed) throw invalidResponse();
		for (const value of parsed.sessions) {
			const row = asRecord(value);
			if (
				!row ||
				typeof row.session_id !== "string" ||
				typeof row.workspace_id !== "string"
			) {
				continue;
			}
			const key = sessionKey(row.workspace_id, row.session_id);
			if (batch.has(key) && !listed.has(key)) listed.set(key, hostBuild(row));
		}
	}
	return Object.fromEntries(
		asked.map(({ agentId, sessionId, workspaceId }) => [
			agentId,
			{
				sessionId,
				workspaceId,
				build: listed.get(sessionKey(workspaceId, sessionId)) ?? UNCHECKED,
			},
		]),
	);
}

function requester(profileId: string): DureBackendRequester {
	return createDureBackendRequester({
		profileId,
		invalidResponseCode: "agent_host_build_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_host_build_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_host_build_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

const reading = new Map<string, Promise<void>>();

/** Reads again what `profileId`'s backend lists of its agents, as the store
 * holds them now; one read at a time per backend. */
export function readAgentHostBuilds(
	profileId: string,
	request: DureBackendRequester = requester(profileId),
): Promise<void> {
	const current = reading.get(profileId);
	if (current) return current;
	const { agents, projects } = useStore.getState();
	const asked = agents.flatMap((agent) => {
		const owner = agentHostAsk(
			agent,
			projects.find((project) => project.id === agent.projectId),
		);
		return owner?.profileId === profileId ? [owner.ask] : [];
	});
	const read = readBackendHostBuilds(asked, request)
		.then(
			(answered) => ({ agents: answered, failed: false }),
			() => ({
				agents:
					useAgentHostBuildStore.getState().backends[profileId]?.agents ?? {},
				failed: true,
			}),
		)
		.then((reads) => {
			useAgentHostBuildStore.setState((state) => ({
				backends: { ...state.backends, [profileId]: reads },
			}));
		})
		.finally(() => reading.delete(profileId));
	reading.set(profileId, read);
	return read;
}

/** Records what a restart answered: `agentId`'s Host now runs `release`, the
 * one its backend starts Hosts on, so it no longer counts as older before
 * the next read. */
export function noteAgentRestarted(agentId: string, release: string): void {
	const { agents, projects } = useStore.getState();
	const agent = agents.find((one) => one.id === agentId);
	const owner =
		agent &&
		agentHostAsk(
			agent,
			projects.find((project) => project.id === agent.projectId),
		);
	if (!owner) return;
	useAgentHostBuildStore.setState((state) => {
		const backend = state.backends[owner.profileId];
		return {
			backends: {
				...state.backends,
				[owner.profileId]: {
					agents: {
						...backend?.agents,
						[agentId]: {
							sessionId: owner.ask.sessionId,
							workspaceId: owner.ask.workspaceId,
							build: { kind: "running", release },
						},
					},
					failed: backend?.failed ?? false,
				},
			},
		};
	});
}
