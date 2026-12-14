import {
	createContext,
	type ReactNode,
	useContext,
	useEffect,
	useMemo,
	useSyncExternalStore,
} from "react";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { useOptionalTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { createTauriTeamClient } from "@/lib/ipc/teamClient";
import { createTauriJoinCalls, createTauriWorkspaceCalls } from "@/lib/ipc/teamFlows";
import { attachTeamWindowServices } from "@/lib/team/teamWindowServices";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { createPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import { channelsTabShown, teamSpace } from "@/lib/team/teamSpace";
import type { TeamSpaceStatus } from "@/lib/team/teamSpaceSource";

const TeamSpaceShown = createContext(false);
const TeamSpaceSaid = createContext<TeamSpaceStatus | undefined>(undefined);

/** A window whose stored tab is Channels while the team space does not show
 * goes back to the deck, in the store too, so everything that follows the
 * main view (shortcuts, attention, notifications) sees Spaces. */
function leaveChannels() {
	const sidebar = useWindowSidebarStore.getState();
	if (sidebar.tab === "channels") sidebar.showSpaces();
}

/** Whether the Channels tab shows, under the app's team space root. */
export function useChannelsTabShown(): boolean {
	return useContext(TeamSpaceShown);
}

function Shown({
	offered,
	link,
	hosted,
	children,
}: {
	offered: boolean;
	link: boolean;
	hosted: number;
	children: ReactNode;
}) {
	const joined = useOptionalTeamChannels()?.snapshot.organizations.length ?? 0;
	const shown = channelsTabShown({ offered, link, hosted }, joined);
	// Until the device listed its workspaces, none is known to be missing.
	// Then, with none, the tab goes, or never came.
	const listed = useOptionalTeamFlows()?.snapshot.ready === true;
	useEffect(() => {
		if (listed && !shown) leaveChannels();
	}, [listed, shown]);
	return <TeamSpaceShown.Provider value={shown}>{children}</TeamSpaceShown.Provider>;
}

/** This computer's team space and its switch, under the app's team space
 * root: nothing until the backend said. */
export function useTeamSpace(): TeamSpaceStatus | undefined {
	return useContext(TeamSpaceSaid);
}

/** The team space under the whole app window, when the backend says its
 * link may start: one client over the device client for the Channels
 * sidebar and main area together. Where the switch is offered and off, only
 * this device's own list of its workspaces, for Settings. Otherwise nothing
 * of it is there, and no team call is made. */
export function TeamSpaceRoot({ children }: { children: ReactNode }) {
	const space = useSyncExternalStore(teamSpace.subscribe, teamSpace.getSnapshot);
	useEffect(() => teamSpace.start(), []);
	const link = space?.link === true;
	const paused = space?.offered === true && !link;
	// Known not to be there. Not known yet, the stored tab is left as it is.
	const none = space !== undefined && !link && !paused;
	useEffect(() => {
		if (none) leaveChannels();
	}, [none]);
	const client = useMemo(() => {
		if (!link && !paused) return undefined;
		const made = createTauriTeamClient();
		return link ? made : createPausedTeamClient(made);
	}, [link, paused]);
	const mounted = client !== undefined;
	const flows = useMemo(
		() => (mounted ? { join: createTauriJoinCalls(), workspace: createTauriWorkspaceCalls() } : undefined),
		[mounted],
	);
	// The same providers whether the link is on or not, or not known yet:
	// the app under them is never mounted again when the hub's word comes.
	return (
		<TeamSpaceSaid.Provider value={space}>
			<TeamClientSource client={client} flows={flows} attach={attachTeamWindowServices}>
				<Shown offered={space?.offered === true} link={link} hosted={space?.hosted ?? 0}>
					{children}
				</Shown>
			</TeamClientSource>
		</TeamSpaceSaid.Provider>
	);
}
