// The person's personal workspace on any of their backends (#2825): whether
// it is there, and the requests that go to it. A server is asked over the
// connection this app has to it.
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { askWorkspace, personalCalls, workspaceCalls } from "@/lib/ipc/personalWorkspace";
import { readTeamError, type TeamRefused } from "@/lib/team/client/contract";
import { messageFeatures } from "@/lib/team/client/messageFeatures";
import {
	type PersonalCalls,
	type PersonalWorkspaceFacts,
	reached,
	UNREADABLE,
} from "@/lib/team/client/personalTeamClient";
import { record } from "@/lib/team/client/wireReaders";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import type { ConversationId, PrincipalId, SecretSupport } from "@/lib/team/teamModel";

/** What a backend lists once it keeps what its agents say to the person and
 * lists it: before that, none of it is asked for. */
const KEEPS_WHAT_AGENTS_SAY = ["kept_notices.v1", "conversations.recent.v1"];
/** What a backend lists once it keeps files. */
const KEEPS_FILES = "files.v1";
/** What a backend lists once a message there can say which one it answers:
 * this computer's, and a server's, whose agents' questions show as cards
 * (#2825). */
const KEEPS_ANSWERS = "conversations.ask.v1";
/** What a backend lists once the person can keep an answer as decided for
 * its project (#2846). Only this computer's: a server's backend owns what its
 * projects allow, so a decision kept here holds for none of them. */
const KEEPS_DECISIONS = "conversations.decisions.v1";
/** What a backend lists once what was said there can be searched (#3270). */
const SEARCHES = "search.v1";

/** What this computer's backend lists while it holds a value the person
 * gives one command of an agent's (#2843). */
const HOLDS_SECRETS = "team.personal_secret.v1";
const RELEASE_ONCE = "agent_secret.release_once.v1";
/** What it lists once it ends all of a kept value's use when told (#4625). */
const ENDS_KEPT = "agent_secret.kept.v1";
/** What a backend from before the request itself comes to: this computer's,
 * and a server's. */
const FROM_BEFORE: ReadonlySet<string> = new Set(["hosting.update", "hosting.server_update"]);
/** The longest page a server may be asked for. */
const MOST_ITEMS = 50;

/** A backend's word on its workspace: open, not made yet because no agent
 * there said anything, from before it kept what its agents say, or no word
 * for now. */
export type WorkspaceStatus =
	| {
			says: "open";
			workspace: PersonalWorkspaceFacts;
			/** Can read an existing DM without opening one. */
			directWith?: true;
			/** Files can be sent there and read. */
			files: boolean;
			/** A message there can say which one it answers. */
			answers?: true;
			/** The person can keep an answer as decided for its project. */
			decisions?: true;
			/** What was said there can be searched. */
			search?: true;
			/** A value the person gives one command of an agent's can be
			 * given there: this computer's backend only. */
			secrets?: SecretSupport;
			/** A value can be kept for a project and given again via this backend. */
			keepsSecrets?: true;
	  }
	| { says: "empty" }
	| { says: "old" }
	| { says: "unreachable" };

/** Whether this computer's backend takes kept values, its workspace open yet
 * or not. */
export async function keepsSecretsHere(): Promise<boolean> {
	const answered = await askWorkspace({ profile: LOCAL_BACKEND_PROFILE }, "status", {}).catch(() => undefined);
	const features = record(record(answered)?.personal)?.features;
	return Array.isArray(features) && features.includes(ENDS_KEPT);
}

// An open transcript and the list can lose the same connection together.
// Share only the outstanding check, never a previous answer.
const checking = new Map<string, Promise<WorkspaceStatus>>();
export function backendWorkspace(profile: string, freshness?: "afterOpen"): Promise<WorkspaceStatus> {
	const pending = checking.get(profile);
	// An older poll may have seen an empty workspace before the first open.
	if (pending) return freshness === "afterOpen" ? pending.then(() => backendWorkspace(profile)) : pending;
	const status = readStatus(profile).finally(() => checking.delete(profile));
	checking.set(profile, status);
	return status;
}

async function readStatus(profile: string): Promise<WorkspaceStatus> {
	let answered: unknown;
	try {
		answered = await askWorkspace({ profile }, "status", {});
	} catch (error) {
		return { says: FROM_BEFORE.has(readTeamError(error).refused.reason) ? "old" : "unreachable" };
	}
	const personal = record(record(answered)?.personal);
	const offered = Array.isArray(personal?.features) ? personal.features : [];
	if (!KEEPS_WHAT_AGENTS_SAY.every((feature) => offered.includes(feature))) return { says: "old" };
	const { organizationId, person } = personal ?? {};
	const here = profile === LOCAL_BACKEND_PROFILE;
	const release: SecretSupport = !offered.includes(RELEASE_ONCE) ? "onSuccess"
		: !offered.includes("agent_secret.send_first.v1") ? "once"
		: !offered.includes("agent_secret.until.v1") ? "sendFirst"
		: offered.includes("agent_secret.send_first_until.v1") ? "sendFirstUntil" : "until";
	if (typeof organizationId === "string" && typeof person === "string")
		return {
			says: "open",
			workspace: { organization: organizationId, person, ...messageFeatures(offered) },
			...(offered.includes("conversations.direct_with.v1") ? { directWith: true as const } : {}),
			files: offered.includes(KEEPS_FILES),
			...(offered.includes(KEEPS_ANSWERS) ? { answers: true as const } : {}),
			...(here && offered.includes(KEEPS_DECISIONS) ? { decisions: true as const } : {}),
			...(offered.includes(SEARCHES) ? { search: true as const } : {}),
			...(!here && offered.includes("agent_secret.server_kept.v1") ? { keepsSecrets: true as const } : {}),
			...(here && offered.includes(HOLDS_SECRETS) ? { secrets: release, ...(offered.includes(ENDS_KEPT) ? { keepsSecrets: true as const } : {}) } : {}),
		};
	return { says: personal?.unavailable ? "unreachable" : "empty" };
}

/** The person's conversation with an agent, and who the agent is in it. */
export interface OpenedConversation {
	conversation: ConversationId;
	principal: PrincipalId;
}

/** The person's conversation with one of that backend's agents, by its id
 * there: the same one each time. A backend without a workspace makes it. */
export const openBackendConversation = (profile: string, agentId: string): Promise<OpenedConversation | TeamRefused> =>
	reached(
		() => askWorkspace({ profile }, "open", { agentId }),
		({ conversation, principal }) =>
			typeof conversation === "string" && typeof principal === "string" ? { conversation, principal } : UNREADABLE,
	);

/** The requests of `PersonalCalls` to the backend behind `profile`, where the
 * person is `person`. A server is not asked which agents it runs: each row of
 * the list says who it is with. */
export function backendCalls(profile: string, person: string): PersonalCalls & FileCalls {
	if (profile === LOCAL_BACKEND_PROFILE) return personalCalls;
	const calls = workspaceCalls({ profile, person });
	return { ...calls, watch: (cursor, limit, reads) => calls.watch(cursor, Math.min(limit, MOST_ITEMS), reads) };
}
