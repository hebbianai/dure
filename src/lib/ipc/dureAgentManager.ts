// Each Agent's manager link as its backend owns it (#1288): the parent its
// Run recorded, and where a person put it (Move under, `dure runs parent`).
// The backend refuses the agent itself, a manager below it and a manager on
// another backend; which managers a person is offered (the same project) is
// the client's rule. It announces each choice to every client, so a choice
// made while the app was closed, or from the CLI while it is open, reaches the
// Work view.
//
// Which of this computer's agents a server's agent is under, only this
// computer's backend knows (#2823), so it is asked with the server's profile.
import { parseAgentRunParentV1 } from "@/lib/agents/agentRunParent";
import {
	type AgentManagerChoiceV1,
	parseAgentManagerChoiceV1,
} from "@/lib/agents/relations/agentManagerChoice";
import type { AgentManagerLinkV1 } from "@/lib/agents/relations/agentManagerLink";
import { t } from "@/lib/i18n";
import {
	type DureAgentChangeEventV1,
	subscribeDureAgentChanges,
} from "@/lib/ipc/dureAgentChanges";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	type DureBackendOperation,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type {
	DureBackendFeedOptionsV1,
	DureBackendFeedSubscriptionV1,
} from "@/lib/ipc/dureBackendFeed";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const CAPABILITY = "agent_manager.v1";
/** Naming the server whose Agents a request is about. */
const SERVERS_CAPABILITY = "agent_manager.servers.v1";
/** The older read, of Run parents alone. */
const RUN_PARENTS_CAPABILITY = "agent_spawn.parents.v1";
/** The profile of this computer's backend. */
const LOCAL = "local";
/** The most Agents one request names; the backend refuses more. */
export const AGENT_MANAGER_BATCH = 128;

/** The backend predates what it was asked: manager links, links across
 * computers, or even Run parents. Asking it again until it is replaced only
 * fails the same way, and moving an agent there needs an update. */
export function agentManagerUnsupported(error: unknown): boolean {
	return [CAPABILITY, SERVERS_CAPABILITY, "agent_manager.notices.v1", RUN_PARENTS_CAPABILITY].some(
		(capability) => dureBackendCapabilityMissing(error, capability),
	);
}

/** One answer: each Agent's facts keyed by Agent id, and the Agents whose
 * facts the backend could not read now. It says nothing of one in neither. */
export interface AgentManagerLinksReadV1 {
	readonly links: ReadonlyMap<string, AgentManagerLinkV1>;
	readonly unread: ReadonlySet<string>;
	/** What each Agent the backend knows is called (#1978), null for one nobody
	 * named. Left out by a backend that predates it, and for a server's Agents,
	 * which that server names. */
	readonly names?: ReadonlyMap<string, string | null>;
	/** The schedule that began each Agent's Run, for those one did. */
	readonly scheduleNames?: ReadonlyMap<string, string>;
}

/** Whom to ask about Agents: the backend that runs them, or this computer's
 * about those of the server `serverProfileId` reaches. */
export interface AgentManagerSource {
	readonly profileId: string;
	readonly serverProfileId?: string;
}

/** What this computer's backend knows of the Agents that server runs. */
export function agentManagerSourceHere(
	serverProfileId: string,
): AgentManagerSource {
	return { profileId: LOCAL, serverProfileId };
}

/** Every backend that holds facts of the Agents `profileId` runs. */
export function agentManagerSources(profileId: string): AgentManagerSource[] {
	return profileId === LOCAL
		? [{ profileId }]
		: [{ profileId }, agentManagerSourceHere(profileId)];
}

function requestBody(
	{ serverProfileId }: AgentManagerSource,
	agentIds: readonly string[],
) {
	return {
		schemaVersion: 1,
		...(serverProfileId ? { profileId: serverProfileId } : {}),
		agentIds: [...agentIds],
	};
}

function requester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_manager_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_manager_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_manager_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"agent_manager_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** Each of these Agents' manager facts, as this backend reads them now. A
 * backend that predates manager links answers with its Run parents. */
export async function readAgentManagerLinks(
	source: AgentManagerSource,
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<AgentManagerLinksReadV1> {
	const read = async (operation: DureBackendOperation, entries: string) => {
		const { result } = await requester(source.profileId, invokeCommand)(
			operation,
			requestBody(source, agentIds),
			{ kind: "complete_selected_snapshot" },
		);
		const links = parseLinks(result, entries, new Set(agentIds));
		if (!links) throw invalidResponse();
		return links;
	};
	try {
		const { links, leadsNotTold, ...said } = await read("agent_manager.links", "links");
		// It keeps the choices, so that an Agent has none is an answer too.
		const facts = agentIds
			.filter((agentId) => !said.unread.has(agentId))
			.map((id) => [id, { managerChoice: null, leadNotTold: leadsNotTold.has(id), ...links.get(id) }] as const);
		return { ...said, links: new Map(facts) };
	} catch (error) {
		if (source.serverProfileId || !agentManagerUnsupported(error)) throw error;
		const { links, unread } = await read("agent_spawn.parents", "runParents");
		return { links, unread };
	}
}

/** The same worker-to-recipient IDs appear on a link read and on a
 * top-level move. The backend resolves them independently of the listing. */
function readNoticeParents(value: unknown): Map<string, string> | undefined {
	const record = asRecord(value ?? {});
	if (!record) return undefined;
	const parents = new Map<string, string>();
	for (const [worker, agentId] of Object.entries(record)) {
		if (typeof agentId !== "string" || agentId === worker || !parseAgentRunParentV1({ agentId })) {
			return undefined;
		}
		parents.set(worker, agentId);
	}
	return parents;
}

/** Exactly one answer per requested Agent at most, each with a fact; anything
 * else is not this read's answer. */
function parseLinks(
	value: unknown,
	entries: string,
	requested: ReadonlySet<string>,
): (AgentManagerLinksReadV1 & { readonly leadsNotTold: ReadonlySet<string> }) | undefined {
	const result = asRecord(value);
	const answers = result?.[entries];
	if (
		result?.schemaVersion !== 1 ||
		!Array.isArray(answers) ||
		!Array.isArray(result.unread)
	) {
		return undefined;
	}
	const noticeParents = readNoticeParents(result.noticeParents);
	if (!noticeParents) return undefined;
	const links = new Map<string, AgentManagerLinkV1>();
	for (const entry of answers) {
		const item = asRecord(entry);
		const agentId = item?.agentId;
		if (
			!item ||
			!hasOnlyKeys(item, ["agentId", "runParent", "managerChoice"]) ||
			typeof agentId !== "string" ||
			!requested.has(agentId) ||
			links.has(agentId)
		) {
			return undefined;
		}
		const runParent =
			item.runParent === undefined
				? undefined
				: parseAgentRunParentV1(item.runParent);
		const managerChoice =
			item.managerChoice === undefined
				? undefined
				: parseAgentManagerChoiceV1(item.managerChoice);
		if (
			(item.runParent !== undefined && !runParent) ||
			(item.managerChoice !== undefined && !managerChoice) ||
			(!runParent && !managerChoice)
		) {
			return undefined;
		}
		const noticeParentId = noticeParents.get(agentId);
		links.set(agentId, {
			...(noticeParentId ? { noticeParentId } : {}),
			...(runParent ? { runParent } : {}),
			...(managerChoice ? { managerChoice } : {}),
		});
	}
	const unread = new Set<string>();
	for (const agentId of result.unread) {
		if (
			typeof agentId !== "string" ||
			!requested.has(agentId) ||
			links.has(agentId) ||
			unread.has(agentId)
		) {
			return undefined;
		}
		unread.add(agentId);
	}
	const { leadsNotTold: untold = [] } = result;
	if (
		!Array.isArray(untold) ||
		!untold.every((id): id is string => typeof id === "string" && requested.has(id))
	) {
		return undefined;
	}
	const leadsNotTold = new Set(untold);
	if (result.names === undefined) return { links, unread, leadsNotTold };
	const names = Object.entries(asRecord(result.names) ?? { "": undefined });
	const schedules = Object.entries(asRecord(result.scheduleNames ?? {}) ?? { "": undefined });
	return names.every(
		(entry): entry is [string, string | null] =>
			requested.has(entry[0]) &&
			(entry[1] === null || typeof entry[1] === "string"),
	) &&
		schedules.every(
			(entry): entry is [string, string] =>
				requested.has(entry[0]) && typeof entry[1] === "string",
		)
		? { links, unread, leadsNotTold, names: new Map(names), scheduleNames: new Map(schedules) }
		: undefined;
}

/** Back where an Agent was before a person moved it. */
const LET_GO: AgentManagerChoiceV1 = { runParent: true };

export type MoveNotice =
	| "quiet"
	| "unchanged"
	| "update"
	| "unsent"
	| {
			readonly agentId: string;
			readonly name?: string;
	  };

/** Release a local listing first for top level and back, even if the server is away. */
export async function chooseAgentManager(
	profileId: string,
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
	managerHere = false,
	invokeCommand?: DureBackendInvoke,
): Promise<ReadonlyMap<string, MoveNotice> | undefined> {
	let retained: ReadonlyMap<string, MoveNotice> | undefined;
	const own = { source: { profileId }, choice: managerChoice };
	const here = {
		source: agentManagerSourceHere(profileId),
		choice: managerHere ? managerChoice : LET_GO,
	};
	const both = "agentId" in managerChoice ? [own, here] : [here, own];
	const steps = managerHere ? [here] : profileId === LOCAL ? [own] : both;
	for (const { source, choice } of steps) {
		try {
			const recipients = await recordChoice(source, agentIds, choice, invokeCommand);
			if (recipients) retained = recipients;
		} catch (error) {
			// A backend that predates the record has none to let go of.
			if (!("runParent" in choice && agentManagerUnsupported(error))) {
				throw error;
			}
		}
	}
	return retained;
}

async function recordChoice(
	source: AgentManagerSource,
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
	invokeCommand?: DureBackendInvoke,
): Promise<ReadonlyMap<string, MoveNotice> | undefined> {
	const request = requester(source.profileId, invokeCommand);
	const body = { ...requestBody(source, agentIds), managerChoice };
	let listing: MoveNotice | undefined = source.serverProfileId
		? "unchanged"
		: undefined;
	const { result } = await request(
		"agent_manager.choose",
		listing ? body : { ...body, caller: null },
	).catch((error: unknown) => {
		if (
			listing ||
			!dureBackendCapabilityMissing(error, "agent_manager.notices.v1")
		)
			throw error;
		listing = "update";
		return request("agent_manager.choose", body);
	});
	const receipt = asRecord(result);
	const agents = receipt?.agents;
	if (
		receipt?.schemaVersion !== 1 ||
		JSON.stringify(receipt.managerChoice) !== JSON.stringify(managerChoice) ||
		!Array.isArray(agents) ||
		agents.length !== agentIds.length ||
		!agents.every((entry, index) => {
			const item = asRecord(entry);
			return (
				item?.agentId === agentIds[index] && typeof item.changed === "boolean"
			);
		})
	) {
		throw invalidResponse();
	}
	if (managerChoice === LET_GO) return;
	if (listing) {
		const notice = listing;
		return new Map(agentIds.map((id) => [id, notice] as const));
	}
	const notes = new Map<string, MoveNotice>();
	if (Array.isArray(receipt.unchangedResults)) {
		for (const id of agentIds) {
			if (receipt.unchangedResults.includes(id)) notes.set(id, "unchanged");
		}
	}
	if (!("topLevel" in managerChoice)) {
		for (const id of agentIds) {
			if (
				Array.isArray(receipt.listingOnly) &&
				receipt.listingOnly.includes(id)
			)
				notes.set(id, "unsent");
			if (
				Array.isArray(receipt.leadsNotTold) &&
				receipt.leadsNotTold.includes(id)
			)
				notes.set(id, "quiet");
		}
		return notes.size ? notes : undefined;
	}
	if (!receipt.noticeParents) return notes.size ? notes : undefined;
	const parents = readNoticeParents(receipt.noticeParents);
	const names = asRecord(receipt.names);
	for (const id of agentIds) {
		const agentId = parents?.get(id);
		if (!agentId) continue;
		const name = names?.[agentId];
		notes.set(id, {
			agentId,
			...(typeof name === "string" && name.trim() ? { name } : {}),
		});
	}
	return notes;
}

export interface AgentNameChangeV1 {
	readonly agentId: string;
	/** Null takes the name somebody gave back. */
	readonly name: string | null;
	/** Dure made the name up; no person did. */
	readonly by?: "agent";
	/** Counts only where nobody named the Agent on that backend. */
	readonly initial?: true;
}

/** Gives an Agent its name on the backend that runs it. Resolves to what it is
 * called there now, null when nobody named it. */
export async function setAgentName(
	profileId: string,
	change: AgentNameChangeV1,
	invokeCommand?: DureBackendInvoke,
): Promise<string | null> {
	const { result } = await requester(profileId, invokeCommand)(
		"agent_name.set",
		{ schemaVersion: 1, ...change },
	);
	const { name } = result;
	if (result.schemaVersion !== 1 || (name !== null && typeof name !== "string")) {
		throw invalidResponse();
	}
	return name;
}

/** The backend subscription that names each Agent whose manager choice or
 * name another client changed, such as `dure runs parent`. */
const AGENT_MANAGER_CHANGES = {
	operation: "agent_manager.changes.subscribe",
	capability: CAPABILITY,
	topic: "agent_manager.changes",
	subscriptionPrefix: "agent-manager-changes",
	invalidResponseCode: "agent_manager_changes_response_invalid",
	invalidResponseMessage: "ipc.dureRun.invalidResponse",
	requestFailedCode: "agent_manager_changes_transport_failed",
	requestFailedMessage: "ipc.dureRun.requestFailed",
} as const;

/** Subscribe to the manager choice changes of one backend profile. Resolves
 * to `null` when that backend predates manager links. */
export function subscribeDureAgentManagerChanges(
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(
		AGENT_MANAGER_CHANGES,
		profileId,
		onEvent,
		options,
	);
}
