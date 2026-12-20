// Which Dure each agent's Host runs, as the backend that owns the agent lists
// it (`sessions.list`, #2694). A backend is asked about its own agents'
// sessions, which it puts first and probes first, and its answer speaks only
// for them: every other row is dropped where it is read, and of an asked
// row only its session, workspace, Host build and liveness are kept. A list
// holds at most 128 rows, so more agents are asked about in batches.
//
// An answer stands for the Host the agent had when it was asked: once the
// agent moves to another Host, as by a restart or Refresh, it says nothing of
// the agent until the next read.
//
// It reads at a few moments only, since each read starts a Hmux process and
// probes Hosts on the backend's computer: once a backend's release is known
// and when it changes, when the list opens, and at the backend watch's next
// pass after a read that failed or left an asked session unprobed. A failed
// read keeps the last answer.
import { create } from "zustand";
import { agentHostAsk, buildRelease } from "@/lib/agents/agentUpdate";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendRequestError,
	type DureBackendRequester,
} from "@/lib/ipc/dureBackend";
import { isBackendReleaseVersion } from "@/lib/ipc/dureBackendRelease";
import { asRecord } from "@/lib/payloadGuards";
import { useStore } from "@/store";
import type { HmuxManagedStopFenceV1 } from "@/types";
import {
	MAX_SESSIONS_LIST_ITEMS,
	parseSessionsListResult,
	SESSION_QUERY_SCHEMA_VERSION,
} from "../../../cli/lib/contracts/sessions-list.mjs";

/** How long a backend may probe Hosts for one list: the asked sessions come
 * first, and one it had no time for comes back unprobed. */
const PROBE_BUDGET_MS = 5_000;

/** One agent's session, as its backend is asked about it, with the Host
 * generation the agent had then (its binding's stop fence, when it has one). */
export interface AgentHostAsk {
	agentId: string;
	sessionId: string;
	workspaceId: string;
	stopFence?: HmuxManagedStopFenceV1;
}

/** What a backend's list said of one asked session:
 * - `running`: a live Host on that Dure release;
 * - `stopped`: probed, and no live Host runs it;
 * - `unprobed`: not probed, or not in the answer: asked again at the next
 *   watch pass;
 * - `unreleased`: a live Host on a build that isn't a Dure release. */
export type AgentHostBuild =
	| { readonly kind: "running"; readonly release: string }
	| { readonly kind: "stopped" }
	| { readonly kind: "unprobed" }
	| { readonly kind: "unreleased" };

/** What one read said of one agent, with what it was asked about. */
type AgentHostRead = AgentHostAsk & { readonly build: AgentHostBuild };

/** One backend's last answer, by agent. `readAgain`: its last read failed,
 * and `agents` is from the one before, or it left an asked session
 * unprobed. */
export interface BackendHostReads {
	readonly agents: Readonly<Record<string, AgentHostRead>>;
	readonly readAgain: boolean;
}

/** Each backend's last answer, by backend profile. */
export const useAgentHostBuildStore = create<{
	backends: Readonly<Record<string, BackendHostReads>>;
}>(() => ({ backends: {} }));

const UNPROBED: AgentHostBuild = { kind: "unprobed" };
const STOPPED: AgentHostBuild = { kind: "stopped" };
const UNRELEASED: AgentHostBuild = { kind: "unreleased" };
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
			: UNRELEASED;
	}
	return typeof row.health === "string" && ENDED.has(row.health)
		? STOPPED
		: UNPROBED;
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
		asked.map((ask) => [
			ask.agentId,
			{
				...ask,
				build: listed.get(sessionKey(ask.workspaceId, ask.sessionId)) ?? UNPROBED,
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

/** The backends with a read going, and those asked to read again after it. */
const reading = new Map<string, Promise<void>>();
const readAfter = new Set<string>();
/** The release each backend was last read for. */
const readFor = new Map<string, string>();

/** The agents `profileId`'s backend owns, as the store holds them now. */
function askedOf(profileId: string): AgentHostAsk[] {
	const { agents, projects } = useStore.getState();
	return agents.flatMap((agent) => {
		const owner = agentHostAsk(
			agent,
			projects.find((project) => project.id === agent.projectId),
		);
		return owner?.profileId === profileId ? [owner.ask] : [];
	});
}

/** Reads again what `profileId`'s backend lists of its agents. One read goes
 * at a time per backend: asked during one, it reads once more after it, for
 * the agents the store holds then. */
export function readAgentHostBuilds(
	profileId: string,
	request: DureBackendRequester = requester(profileId),
): Promise<void> {
	const current = reading.get(profileId);
	if (current) {
		readAfter.add(profileId);
		return current;
	}
	const read = readBackendHostBuilds(askedOf(profileId), request)
		.then(
			(agents): BackendHostReads => ({
				agents,
				readAgain: Object.values(agents).some(
					({ build }) => build.kind === "unprobed",
				),
			}),
			(): BackendHostReads => ({
				agents:
					useAgentHostBuildStore.getState().backends[profileId]?.agents ?? {},
				readAgain: true,
			}),
		)
		.then((answer) => {
			useAgentHostBuildStore.setState((state) => ({
				backends: { ...state.backends, [profileId]: answer },
			}));
		})
		.finally(() => {
			reading.delete(profileId);
			if (readAfter.delete(profileId)) void readAgentHostBuilds(profileId, request);
		});
	reading.set(profileId, read);
	return read;
}

/** A pass of the backend watch found `profileId`'s backend on `release`: it
 * is read when that release wasn't read yet, or when its last read asks for
 * another. */
export function readAgentHostBuildsAtPass(
	profileId: string,
	release: string,
	request?: DureBackendRequester,
): void {
	const readAgain =
		useAgentHostBuildStore.getState().backends[profileId]?.readAgain === true;
	if (readFor.get(profileId) === release && !readAgain) return;
	readFor.set(profileId, release);
	void readAgentHostBuilds(profileId, request);
}

export function resetAgentHostBuildReadsForTest(): void {
	reading.clear();
	readAfter.clear();
	readFor.clear();
	useAgentHostBuildStore.setState({ backends: {} });
}
