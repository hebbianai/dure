// The one list of the person's conversations with their agents in this window
// (#2825), over the app's own backends.
import { useEffect, useSyncExternalStore } from "react";
import { noticeProfiles } from "@/lib/agents/agentNoticeFeed";
import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import { t } from "@/lib/i18n";
import { backendCalls, backendWorkspace, openBackendConversation } from "@/lib/ipc/backendWorkspace";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { spread } from "@/lib/team/client/pacing";
import {
	createDirectConversations,
	type DirectConversations,
	type DirectConversationsState,
} from "@/lib/team/direct/directConversations";
import { forgetServers, keptPostsOf, rememberedServers, rememberServer } from "@/lib/team/direct/directMemory";
import { directSources } from "@/lib/team/direct/directServers";
import { useStore } from "@/store";

let made: DirectConversations | undefined;

/** This window's list. Its backends are told by `followSources`. */
export function directConversations(): DirectConversations {
	made ??= createDirectConversations({
		status: backendWorkspace,
		calls: backendCalls,
		openWith: openBackendConversation,
		kept: keptPostsOf,
		personName: t("team.personal.you"),
		shown: rememberServer,
	});
	return made;
}

/** Keeps the list's backends those of this app, until the returned function
 * is called. */
function followSources(list: DirectConversations): () => void {
	let turn = 0;
	let failures = 0;
	let again: ReturnType<typeof setTimeout> | undefined;
	const tell = async () => {
		const mine = ++turn;
		clearTimeout(again);
		// None at all is also what connections that can't be opened come to, so
		// no server is known to be gone then, and they are read again later.
		const profiles = await listDureBackendProfilesIfAny().catch(() => []);
		if (mine !== turn) return;
		if (profiles.length > 0) {
			failures = 0;
			forgetServers(new Set(profiles.map(({ id }) => id)));
		} else {
			again = setTimeout(() => void tell(), spread(backendFeedRetryDelayMs(failures)));
			failures += 1;
			if (list.getState().sources.length > 0) return;
		}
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
	void tell();
	return () => {
		turn += 1;
		clearTimeout(again);
		unsubscribe();
	};
}

const sameProfiles = (one: ReadonlySet<string>, other: ReadonlySet<string>) =>
	one.size === other.size && [...one].every((profile) => other.has(profile));

/** The list, kept current while whoever calls this is on the screen. */
export function useDirectConversations(): DirectConversationsState {
	const list = directConversations();
	useEffect(() => {
		const unfollow = followSources(list);
		const stop = list.watch();
		return () => {
			stop();
			unfollow();
		};
	}, [list]);
	return useSyncExternalStore(list.subscribe, list.getState);
}
