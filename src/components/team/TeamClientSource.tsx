import { type ReactNode, useEffect, useMemo, useSyncExternalStore } from "react";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { type TeamFlowsCalls, TeamFlowsSource } from "@/components/team/flows/TeamFlowsSource";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { useChannelsView } from "@/lib/team/channelsViewStore";

/** The Channels view over a host: the client state of every joined
 * workspace, read through one TeamClient and kept current by its watch,
 * given to the view as the same source the fixture gives. With `flows`, the
 * workspace flows read the same state (`TeamFlowsSource`). */
export function TeamClientSource({
	client,
	flows,
	children,
}: {
	client: TeamClient;
	flows?: TeamFlowsCalls;
	children: ReactNode;
}) {
	const store = useMemo(() => createTeamClientStore(client), [client]);
	useEffect(() => {
		void store.start();
		return () => store.stop();
	}, [store]);
	const state = useSyncExternalStore(store.subscribe, store.getState);
	const organization = useChannelsView((view) => view.organization);
	const actions = useMemo(() => channelsActions(store), [store]);
	const snapshot = useMemo(() => channelsSnapshot(state, organization), [state, organization]);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	return (
		<TeamChannelsProvider source={source}>
			{flows ? (
				<TeamFlowsSource store={store} calls={flows}>
					{children}
				</TeamFlowsSource>
			) : (
				children
			)}
		</TeamChannelsProvider>
	);
}
