// The TeamClient port over the device client (`src-tauri/src/team/commands.rs`):
// every call is the `team` plugin's, and what comes back is read by the
// contract's readers for the device client's forms. Rust checks the caller,
// signs from its own bytes and checks everything a host sends; nothing here
// is trusted beyond being read.
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { pageGeneration } from "@/lib/ipc/conversations";
import {
	readAgain,
	readNews,
	readPeople,
	readReplied,
	readShown,
	readSignedAgain,
	readTeamError,
	readUnsent,
	type TeamCommand,
	type TeamRefused,
} from "@/lib/team/client/contract";
import type { JoinedWorkspace, TeamClient } from "@/lib/team/client/teamClient";
import { record, text } from "@/lib/team/client/wireReaders";
import { settleWithin } from "@/lib/scheduling/settleWithin";
import type { OrganizationId, TeamOutcome } from "@/lib/team/teamModel";
import type { TeamSpaceStatus } from "@/lib/team/teamSpaceSource";

/** The least time between a watch that ended and the next (the device
 * client keeps the same floor), doubling up to the longest while one does
 * not hold. */
const RESTART_MS = 1_000;
const MAX_RESTART_MS = 30_000;

const call = <T>(command: string, args?: Record<string, unknown>) =>
	invoke<T>(`plugin:team|${command}`, args);

/** A call's value read, or its error as the view's refusal. */
async function settled<T, R>(request: Promise<T>, read: (value: T) => R): Promise<R | TeamRefused> {
	try {
		return read(await request);
	} catch (error) {
		return readTeamError(error);
	}
}

/** A workspace as the device lists it, when it reads as one. */
function readWorkspace(value: unknown): JoinedWorkspace | undefined {
	const doc = record(value);
	if (!doc || typeof doc.id !== "string" || typeof doc.principal !== "string") return undefined;
	return {
		id: doc.id,
		principal: doc.principal,
		...(typeof doc.name === "string" && doc.name ? { name: doc.name } : {}),
		prompts: doc.prompts === true,
		manages: doc.manages === true,
		founded: doc.founded === true,
	};
}

/** A command as the device client takes it: the core's command, and apart
 * from it the message the window shows by its author and client id (an
 * edit's, a deletion's, or a reply's root) with, for an edit or deletion,
 * the thread it is in. The core's command itself carries neither. */
function apart(command: TeamCommand) {
	switch (command.do) {
		case "edit":
		case "delete": {
			const { target, thread, ...document } = command;
			return { command: document, target, ...(thread === undefined ? {} : { thread }) };
		}
		case "post": {
			const { target, ...document } = command;
			return { command: document, ...(target ? { target } : {}) };
		}
		default:
			return { command };
	}
}

export function createTauriTeamClient(): TeamClient {
	return {
		workspaces: async () => {
			const listed = await call<unknown>("workspaces");
			return (Array.isArray(listed) ? listed : []).flatMap((each) => readWorkspace(each) ?? []);
		},
		query: (organization, query) => {
			// Who is in the organization comes from the log the device client
			// followed, never from the host's list.
			if (query.read === "people")
				return settled(call<unknown>("people", { organization }), readPeople);
			return settled(call<unknown>("query", { organization, query }), readShown);
		},
		command: (organization, command) =>
			settled(call<unknown>("command", { organization, ...apart(command) }), readReplied),
		watch: (organization, onWatched) => {
			let stopped = false;
			let token: number | undefined;
			let timer: ReturnType<typeof setTimeout> | undefined;
			let wait = RESTART_MS;
			const stop = (at: number | undefined) => {
				if (at !== undefined) void call("watch_stop", { organization, token: at }).catch(() => {});
			};
			/** Watched anew after a while, longer each time until a batch comes. */
			const later = () => {
				// One try at a time: a start that both ends on its channel and
				// is refused asks again once.
				if (stopped || timer !== undefined) return;
				timer = setTimeout(() => {
					timer = undefined;
					void start(true);
				}, wait);
				wait = Math.min(wait * 2, MAX_RESTART_MS);
			};
			/** `again`: it was watched before, and what came since went past this
			 * window. Where another one watches still or again, this one joins
			 * it and is told only what comes from now on, so it reads again. */
			const start = async (again: boolean) => {
				if (stopped) return;
				const channel = new Channel<unknown>();
				channel.onmessage = (value) => {
					if (stopped) return;
					const news = readNews(value);
					if (news.news === "watched") {
						wait = RESTART_MS;
						onWatched(news.watched);
					}
					// A watch that ended may have passed something over: read
					// again, and watch anew unless this device was removed or
					// left. Then the workspace is gone, in every window.
					if (news.news === "ended") {
						token = undefined;
						if (news.code === "team_removed" || news.code === "team_left")
							onWatched({ gap: true, events: [], removed: true });
						else {
							onWatched({ gap: true, events: [] });
							later();
						}
					}
				};
				try {
					const generation = await pageGeneration();
					const started = await call<number>("watch", { organization, generation, onNews: channel });
					if (stopped) return stop(started);
					token = started;
					if (again) onWatched({ gap: true, events: [] });
				} catch {
					// Refused (busy, unreachable, a page that reloaded): asked again.
					later();
				}
			};
			void start(false);
			return () => {
				stopped = true;
				if (timer !== undefined) clearTimeout(timer);
				stop(token);
			};
		},
		unsent: (organization) => settled(call<unknown>("unsent", { organization }), readUnsent),
		tryAgain: (organization, message) =>
			settled(call<unknown>("try_again", { organization, message }), (value) =>
				value === null ? null : readReplied(value),
			),
		tryAllAgain: (organization, except) =>
			settled(call<unknown>("try_all_again", { organization, except }), readAgain),
		resetMemory: (organization) =>
			settled(call<unknown>("reset_memory", { organization }), () => ({ reply: "done" as const })),
		signAgain: (organization) => settled(call<unknown>("sign_again", { organization }), readSignedAgain),
		takeDown: (organization, { conversation, seq, thread, target }) =>
			settled(call<unknown>("take_down", { organization, conversation, seq, thread, target }), readReplied),
		hello: (organization) =>
			settled(call<unknown>("hello", { organization }), (value) => {
				const name = record(value)?.name;
				return typeof name === "string" ? { name } : readTeamError({ code: "team_host_error" });
			}),
	};
}

/** How long the hub's team-space word is waited for. The native read asks
 * the backend a few things in turn (its status, then what it hosts), each
 * within the transport's default 10 s deadline once the backend is up, so
 * a read that still answers does so well inside this. One still out by
 * then (a call left pending while the backend comes up) is one the hub
 * could not answer. */
export const HUB_TEAM_SPACE_ANSWER_MS = 30_000;

export interface TrialWorkspace {
	organizationId: OrganizationId;
	name: string | null;
}

/** Only Settings → Workspaces asks for these names. An older app or a
 * refusal leaves nothing to show. Prefer a known name for each workspace. */
export async function hubTeamTrialWorkspaces(): Promise<TrialWorkspace[]> {
	let entries: unknown;
	try {
		entries = await invoke<unknown>("hub_team_trial_workspaces");
	} catch {
		return [];
	}
	if (!Array.isArray(entries)) return [];
	const byId = new Map<OrganizationId, TrialWorkspace>();
	for (const entry of entries) {
		const { organizationId, name } = record(entry) ?? {};
		if (!text(organizationId) || !organizationId.trim()) continue;
		if ((name !== null && !text(name)) || byId.get(organizationId)?.name) continue;
		byId.set(organizationId, { organizationId, name: name?.trim() || null });
	}
	return [...byId.values()];
}

/** What the team space reads of this computer's phone hub: whether the
 * switch is offered here, whether the team link may start, and how many
 * organizations the backend hosts. The hub's
 * operations are the app's native side's only (`hub_team_space`).
 * `undefined` when the hub could not say, or did not answer within
 * `HUB_TEAM_SPACE_ANSWER_MS`. */
export async function hubTeamSpace(): Promise<TeamSpaceStatus | undefined> {
	try {
		const read = await settleWithin(
			invoke<unknown>("hub_team_space"),
			HUB_TEAM_SPACE_ANSWER_MS,
			undefined,
		);
		const doc = record(read);
		return doc && typeof doc.link === "boolean" && typeof doc.hosted === "number"
			? {
					offered: doc.offered === true,
					link: doc.link,
					hosted: doc.hosted,
					...(typeof doc.hosting === "string" && doc.hosting ? { hosting: doc.hosting } : {}),
				}
			: undefined;
	} catch {
		return undefined;
	}
}

/** Turns team chat on or off for this computer. Taken, the backend keeps it,
 * and every window hears of it. */
export async function turnTeamChat(on: boolean): Promise<TeamOutcome> {
	const answered = await settled(invoke<unknown>("hub_team_link", { on }), () => ({ reply: "done" as const }));
	return "refused" in answered ? { taken: false, notice: answered.refused } : { taken: true };
}

/** Each time team chat's switch was turned, or its offer changed: in this
 * window, another one or from the CLI. */
export const onTeamChatTurned = (changed: (news: { off: boolean }) => void): Promise<() => void> =>
	listen<unknown>("hub://team-switch", ({ payload }) => changed({ off: record(payload)?.on === false }));
