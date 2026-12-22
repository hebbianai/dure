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
import { currentLocalAgents, onLocalAgentNames } from "@/components/team/usePersonalAgents";
import { t } from "@/lib/i18n";
import { type PersonalSpaceStatus, personalCalls } from "@/lib/ipc/personalWorkspace";
import { createTauriTeamClient } from "@/lib/ipc/teamClient";
import { createTauriJoinCalls, createTauriWorkspaceCalls } from "@/lib/ipc/teamFlows";
import { attachTeamWindowServices } from "@/lib/team/teamWindowServices";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { createPausedTeamClient } from "@/lib/team/client/pausedTeamClient";
import { createPersonalTeamClient } from "@/lib/team/client/personalTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { withPersonalTeamClient } from "@/lib/team/client/withPersonalTeamClient";
import {
	directConversations,
	watchServerDirectConversations,
} from "@/lib/team/direct/appDirectConversations";
import { personalSpace } from "@/lib/team/personalSpace";
import { channelsTabShown, teamSpace } from "@/lib/team/teamSpace";
import type { TeamSpaceStatus } from "@/lib/team/teamSpaceSource";
import { publishServerUnread } from "@/lib/team/teamUnreadStore";

const TeamSpaceShown = createContext(false);
const TeamSpaceSaid = createContext<TeamSpaceStatus | undefined>(undefined);
const PersonalSpaceSaid = createContext<PersonalSpaceStatus | undefined>(undefined);

/** Whether this window is seen: one nobody sees watches its personal
 * workspace no more until it is seen again. */
const seen = () => document.visibilityState !== "hidden";
function onSeen(again: () => void): () => void {
	const told = () => {
		if (seen()) again();
	};
	document.addEventListener("visibilitychange", told);
	return () => document.removeEventListener("visibilitychange", told);
}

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
	personal,
	children,
}: {
	offered: boolean;
	link: boolean;
	hosted: number;
	personal: boolean;
	children: ReactNode;
}) {
	const joined = useOptionalTeamChannels()?.snapshot.organizations.length ?? 0;
	const shown = channelsTabShown({ offered, link, hosted }, joined, personal);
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

/** Whether the person's personal workspace is on: nothing until the backend
 * said. */
export function usePersonalSpace(): PersonalSpaceStatus | undefined {
	return useContext(PersonalSpaceSaid);
}

/** The team space under the whole app window, when the backend says its
 * link may start: one client over the device client for the Channels
 * sidebar and main area together. Where the switch is offered and off, only
 * this device's own list of its workspaces, for Settings. While the
 * person's personal workspace is on, its client beside that one (#2651).
 * Otherwise nothing of it is there, and no team call is made. */
export function TeamSpaceRoot({ children }: { children: ReactNode }) {
	const space = useSyncExternalStore(teamSpace.subscribe, teamSpace.getSnapshot);
	useEffect(() => teamSpace.start(), []);
	const personal = useSyncExternalStore(personalSpace.subscribe, personalSpace.getSnapshot);
	useEffect(() => personalSpace.start(), []);
	// Keep server agents' unread messages counted on the Work rail icon and
	// the app icon badge even while Work is not on screen (#2997). Watches
	// only servers so this computer's personal workspace keeps its single watch.
	useEffect(() => {
		const stopPublish = publishServerUnread(directConversations());
		const stopWatch = watchServerDirectConversations();
		return () => {
			stopWatch();
			stopPublish();
		};
	}, []);
	const link = space?.link === true;
	const paused = space?.offered === true && !link;
	// Open, not only on: while it is on and could not be opened, or until the
	// backend's word that it is, the Channels view has no client to show it.
	const personalOpen = personal?.workspace !== undefined;
	// Known not to be there. Not known yet, the stored tab is left as it is.
	const none = space !== undefined && !link && !paused && personal !== undefined && !personalOpen;
	useEffect(() => {
		if (none) leaveChannels();
	}, [none]);
	const team = useMemo(() => {
		if (!link && !paused) return undefined;
		const made = createTauriTeamClient();
		return link ? made : createPausedTeamClient(made);
	}, [link, paused]);
	const organization = personal?.workspace?.organization;
	const person = personal?.workspace?.person;
	const client = useMemo(() => {
		if (organization === undefined || person === undefined) return team;
		const mine = createPersonalTeamClient({ organization, person }, personalCalls, {
			known: currentLocalAgents,
			personName: t("team.personal.you"),
			visible: seen,
			onVisible: onSeen,
		});
		return withPersonalTeamClient({ organization, client: mine }, team);
	}, [team, organization, person]);
	// The personal client names this computer's agents when people are read,
	// and nothing the host tells says one is named otherwise now.
	const attach = useMemo(
		() =>
			organization === undefined
				? attachTeamWindowServices
				: (store: TeamClientStore, attached: TeamClient) => {
						const stopServices = attachTeamWindowServices(store, attached);
						const stopNames = onLocalAgentNames(() => store.readPeople(organization));
						return () => {
							stopServices();
							stopNames();
						};
					},
		[organization],
	);
	// The workspace flows are team chat's: none for the personal one.
	const mounted = team !== undefined;
	const flows = useMemo(
		() => (mounted ? { join: createTauriJoinCalls(), workspace: createTauriWorkspaceCalls() } : undefined),
		[mounted],
	);
	// The same providers whether the link is on or not, or not known yet:
	// the app under them is never mounted again when the hub's word comes.
	return (
		<TeamSpaceSaid.Provider value={space}>
			<PersonalSpaceSaid.Provider value={personal}>
				<TeamClientSource client={client} flows={flows} attach={attach}>
					<Shown
						offered={space?.offered === true}
						link={link}
						hosted={space?.hosted ?? 0}
						personal={personalOpen}
					>
						{children}
					</Shown>
				</TeamClientSource>
			</PersonalSpaceSaid.Provider>
		</TeamSpaceSaid.Provider>
	);
}
