import {
	type ReactNode,
	createContext,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useSyncExternalStore,
} from "react";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import {
	type TeamFlowsCalls,
	TeamFlowsSource,
} from "@/components/team/flows/TeamFlowsSource";
import {
	channelsActions,
	channelsSnapshot,
} from "@/lib/team/client/channelsSource";
import { isPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import {
	createTeamClientStore,
	type TeamClientState,
	type TeamClientStore,
} from "@/lib/team/client/teamClientStore";
import { choiceToShow, useChannelsView } from "@/lib/team/channelsViewStore";
import { restoreIds } from "@/lib/team/restoreNotice";
import { useRestoreNoticeMemory } from "@/lib/team/restoreNoticeStore";
import { conversationOf, type TeamChannelsSource } from "@/lib/team/teamModel";

/** Work has its own personal Channels provider. Keep the joined workspaces
 * available separately so their posts never use the personal route. */
export const JoinedChannels = createContext<(TeamChannelsSource & { client: TeamClient }) | null>(null);

const NOTHING_HELD: TeamClientState = { workspaces: new Map(), read: false };

/** The Channels view over a host: the client state of every joined
 * workspace, read through one TeamClient and kept current by its watch,
 * given to the view as the same source the fixture gives. With `flows`, the
 * workspace flows read the same state (`TeamFlowsSource`).
 *
 * Without a client (the team link off, or not known yet) it gives nothing,
 * and the same providers stay around the app: what is under them is never
 * mounted again when a client comes. */
export function TeamClientSource({
	client,
	flows,
	attach,
	children,
}: {
	client?: TeamClient;
	flows?: TeamFlowsCalls;
	/** What else runs over the store while it is there, such as alerts;
	 * returns how it stops. */
	attach?: (store: TeamClientStore, client: TeamClient) => () => void;
	children: ReactNode;
}) {
	// Turning team chat on or off makes another client. It is the same
	// device's list all along, so no workspace leaves its place meanwhile.
	const last = useRef<TeamClientStore | undefined>(undefined);
	const store = useMemo(() => {
		last.current =
			client &&
			createTeamClientStore(client, {
				before: last.current?.getState(),
				// What a people answer no longer tells is forgotten here.
				onPeople: (organization, restored) =>
					useRestoreNoticeMemory.getState().told(organization, restoreIds(restored)),
			});
		return last.current;
	}, [client]);
	useEffect(() => {
		if (!store) return;
		void store.start();
		return () => store.stop();
	}, [store]);
	useEffect(() => (store && client && attach ? attach(store, client) : undefined), [store, client, attach]);
	const subscribe = useCallback(
		(listener: () => void) => store?.subscribe(listener) ?? (() => {}),
		[store],
	);
	const getState = useCallback(
		() => store?.getState() ?? NOTHING_HELD,
		[store],
	);
	const state = useSyncExternalStore(subscribe, getState);
	// The people are those of the workspace the view shows (`useChannelsSelection`).
	const organization = useChannelsView((view) => {
		const choice = choiceToShow(view, (id, conversation) => {
			const held = state.workspaces.get(id);
			if (!held || held.workspace.personal) return false;
			return conversation === undefined || held.listed.has(conversationOf(conversation).conversation);
		});
		return choice?.organization ?? view.shown;
	});
	const actions = useMemo(
		() => (store ? channelsActions(store, client) : undefined),
		[store, client],
	);
	const snapshot = useMemo(
		() => channelsSnapshot(state, organization, false, "team"),
		[state, organization],
	);
	const source = useMemo(
		() => (actions && client ? { snapshot, actions, client } : null),
		[snapshot, actions, client],
	);
	return (
		<TeamChannelsProvider source={source}>
			<TeamFlowsSource store={store} calls={store ? flows : undefined}>
				<JoinedChannels.Provider value={flows && source && !isPausedTeamClient(source.client) ? source : null}>{children}</JoinedChannels.Provider>
			</TeamFlowsSource>
		</TeamChannelsProvider>
	);
}
