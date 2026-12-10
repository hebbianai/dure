import { createContext, type ReactNode, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { createTauriTeamClient } from "@/lib/ipc/teamClient";
import { createTauriJoinCalls, createTauriWorkspaceCalls } from "@/lib/ipc/teamFlows";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { channelsTabShown, readTeamSpace, type TeamSpaceStatus } from "@/lib/team/teamSpace";

const TeamSpaceShown = createContext(false);

/** What the phone hub said, asked once per app run: again after it could
 * not say. */
let status: Promise<TeamSpaceStatus | undefined> | undefined;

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

function Shown({ hosted, children }: { hosted: number; children: ReactNode }) {
	const { snapshot } = useTeamChannels();
	const joined = snapshot.organizations.length;
	const shown = channelsTabShown({ link: true, hosted }, joined);
	// The last workspace gone: the tab goes with it. Not before the device's
	// list first came, which starts empty.
	const had = useRef(joined);
	useEffect(() => {
		if (had.current > 0 && !shown) leaveChannels();
		had.current = joined;
	}, [joined, shown]);
	return <TeamSpaceShown.Provider value={shown}>{children}</TeamSpaceShown.Provider>;
}

/** The team space under the whole app window, when the backend says its
 * link may start: one client over the device client for the Channels
 * sidebar and main area together. Otherwise nothing of it is there, and no
 * team call is made. */
export function TeamSpaceRoot({ children }: { children: ReactNode }) {
	const [space, setSpace] = useState<TeamSpaceStatus>();
	useEffect(() => {
		let live = true;
		const ask = () => {
			status ??= readTeamSpace();
			void status.then((read) => {
				if (!live) return;
				if (read === undefined) {
					// The hub could not say: asked again when the window is next
					// focused, and the stored tab is left as it is meanwhile.
					status = undefined;
					return;
				}
				setSpace(read);
				if (!read.link) leaveChannels();
			});
		};
		ask();
		window.addEventListener("focus", ask);
		return () => {
			live = false;
			window.removeEventListener("focus", ask);
		};
	}, []);
	const client = useMemo(() => (space?.link ? createTauriTeamClient() : undefined), [space?.link]);
	const flows = useMemo(
		() =>
			space?.link ? { join: createTauriJoinCalls(), workspace: createTauriWorkspaceCalls() } : undefined,
		[space?.link],
	);
	if (!space?.link || !client) return children;
	return (
		<TeamClientSource client={client} flows={flows}>
			<Shown hosted={space.hosted}>{children}</Shown>
		</TeamClientSource>
	);
}
