// The one list of the person's conversations with their agents in this window
// (#2825), over the app's own backends.
import { useEffect, useSyncExternalStore } from "react";
import { noticeProfiles } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import { backendCalls, backendWorkspace, openBackendConversation } from "@/lib/ipc/backendWorkspace";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { currentWindowLabel, hearWindows } from "@/lib/platform/windowBroadcast";
import {
	createDirectConversations,
	type DirectConversations,
	type DirectConversationsState,
} from "@/lib/team/direct/directConversations";
import {
	forgetServers,
	keptPostsOf,
	onKeptPosts,
	rememberedServers,
	rememberServer,
} from "@/lib/team/direct/directMemory";
import { directSources } from "@/lib/team/direct/directServers";
import { readReadMark } from "@/lib/team/readMarkSharing";
import { useStore } from "@/store";

const READ_MARK_EVENT = "team:read-mark";

let made: DirectConversations | undefined;
let following = 0;
let stopFollowing = () => {};

/** This window's list. Its backends are told by `followSources`. */
export function directConversations(): DirectConversations {
	made ??= createDirectConversations({
		status: backendWorkspace,
		calls: backendCalls,
		openWith: openBackendConversation,
		kept: keptPostsOf,
		onKept: onKeptPosts,
		personName: t("team.personal.you"),
		shown: rememberServer,
	});
	return made;
}

/** Keeps the list's backends those of this app, until the returned function
 * is called. */
function followSources(list: DirectConversations): () => void {
	let turn = 0;
	/** No connection was read the last time. */
	let none = false;
	const tell = async () => {
		const mine = ++turn;
		// None at all is also what connections that can't be opened come to, so
		// no server is known to be gone then.
		const profiles = await listDureBackendProfilesIfAny().catch(() => []);
		if (mine !== turn) return;
		none = profiles.length === 0;
		if (none && list.getState().sources.length > 0) return;
		if (!none) forgetServers(new Set(profiles.map(({ id }) => id)));
		const state = useStore.getState();
		list.setSources(
			directSources({
				used: noticeProfiles(state),
				remembered: rememberedServers(),
				profiles,
				hosts: state.sshHosts,
			}),
		);
	};
	const unsubscribe = useStore.subscribe((state, before) => {
		if (state.sshHosts !== before.sshHosts || !sameProfiles(noticeProfiles(state), noticeProfiles(before))) void tell();
	});
	// A backend that is away may have had its connection removed, and
	// connections that were not read may be there by now. Each try to reach it
	// changes the list; being told the same backends again does not.
	const unfollow = list.subscribe(() => {
		if (none || list.getState().sources.some(({ state }) => state === "unreachable")) void tell();
	});
	void tell();
	return () => {
		turn += 1;
		unfollow();
		unsubscribe();
	};
}

const sameProfiles = (one: ReadonlySet<string>, other: ReadonlySet<string>) =>
	one.size === other.size && [...one].every((profile) => other.has(profile));

function holdAppFollow(list: DirectConversations): () => void {
	let over = false;
	following += 1;
	if (following === 1) {
		const own = currentWindowLabel();
		const unfollow = followSources(list);
		const stopHearing = hearWindows(READ_MARK_EVENT, readReadMark, (window, mark) => {
			if (window !== own) list.heardWorkspaceReadMark(mark.organization, mark.conversation, mark.seq);
		});
		stopFollowing = () => {
			stopHearing();
			unfollow();
		};
	}
	return () => {
		if (over) return;
		over = true;
		following -= 1;
		if (following === 0) {
			stopFollowing();
			stopFollowing = () => {};
		}
	};
}

/** Keeps this window's list on the app's backends and current, while the
 * window is seen, until the returned function is called. The Work screen and
 * the menu bar item (#3098) each hold it while they show the list. */
export function watchDirectConversations(): () => void {
	const list = directConversations();
	const unfollow = holdAppFollow(list);
	const stop = list.watch();
	return () => {
		stop();
		unfollow();
	};
}

/** Keeps each server's conversations current while the window is seen,
 * without opening a second watch on this computer's personal workspace, until
 * the returned function is called (#2997). Shares the single watch per server
 * with `watchDirectConversations`. */
export function watchServerDirectConversations(): () => void {
	const list = directConversations();
	const unfollow = holdAppFollow(list);
	const stop = list.watchServers();
	return () => {
		stop();
		unfollow();
	};
}

/** The list, kept current while whoever calls this is on the screen. */
export function useDirectConversations(): DirectConversationsState {
	const list = directConversations();
	useEffect(() => watchDirectConversations(), []);
	return useSyncExternalStore(list.subscribe, list.getState);
}
