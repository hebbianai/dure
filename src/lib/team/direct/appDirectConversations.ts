// The one list of the person's conversations with their agents in this window
// (#2825), over the app's own backends.
import { useEffect, useSyncExternalStore } from "react";
import { noticeProfiles } from "@/lib/agents/agentBackendProfile";
import { t } from "@/lib/i18n";
import { backendCalls, backendWorkspace, openBackendConversation } from "@/lib/ipc/backendWorkspace";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { carryFirstDraft } from "@/lib/team/composerDrafts";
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
import { shareReadMarks } from "@/lib/team/readMarkSharing";
import { supportsSecretUntil } from "@/lib/team/teamModel";
import { secretWorkspaceOpened } from "@/lib/team/direct/secretEnds";
import { personalSpace } from "@/lib/team/personalSpace";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { onLocalBackendUp } from "@/lib/platform/previousBackend";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { directSources } from "@/lib/team/direct/directServers";
import { useStore } from "@/store";

let made: DirectConversations | undefined;

/** This window's list. Its backends are told by `followSources`. */
export function directConversations(): DirectConversations {
	made ??= createDirectConversations({
		status: async (profile, freshness) => {
			const status = await backendWorkspace(profile, freshness);
			if (status.says === "open") {
				if (profile === LOCAL_BACKEND_PROFILE) personalSpace.opened(status.workspace);
				if (supportsSecretUntil(status.secrets) && isMainWindow()) secretWorkspaceOpened();
			}
			return status;
		},
		calls: backendCalls,
		openWith: openBackendConversation,
		kept: keptPostsOf,
		onKept: onKeptPosts,
		followSources: () => followSources(directConversations()),
		personName: t("team.personal.you"),
		shown: rememberServer,
		onConversation: carryFirstDraft,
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
	// A read in another window can arrive before the next watch page, or
	// while this window is hidden. Conversation ids are workspace-local.
	const stopMarks = shareReadMarks({
		heardReadMark({ organization, conversation, seq }) {
			for (const { profile } of list.getState().sources) {
				if (list.workspaceOf(profile)?.organization === organization) list.heardReadMark(profile, conversation, seq);
			}
		},
	});
	// What couldn't be read while this computer's backend started is read now,
	// not after the pause those tries came to (#4418).
	const stopUps = onLocalBackendUp(() => list.again(LOCAL_BACKEND_PROFILE));
	void tell();
	return () => {
		stopUps();
		stopMarks();
		turn += 1;
		unfollow();
		unsubscribe();
	};
}

const sameProfiles = (one: ReadonlySet<string>, other: ReadonlySet<string>) =>
	one.size === other.size && [...one].every((profile) => other.has(profile));

/** Keeps this window's list on the app's backends and current, while the
 * window is seen (or while hidden when `background` is set). Work, the rail,
 * the badge, the menu, quick message and alert withdrawal share both the
 * backend catalog and the single watch per backend. */
export function watchDirectConversations(options?: { background?: boolean }): () => void {
	return directConversations().watch(options);
}

/** The list, kept current while whoever calls this is on the screen. */
export function useDirectConversations(): DirectConversationsState {
	const list = directConversations();
	useEffect(() => watchDirectConversations(), []);
	return useSyncExternalStore(list.subscribe, list.getState);
}
