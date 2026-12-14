import { createContext, type ReactNode, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { createTauriTeamClient } from "@/lib/ipc/teamClient";
import { createTauriJoinCalls, createTauriWorkspaceCalls } from "@/lib/ipc/teamFlows";
import { attachTeamWindowServices } from "@/lib/team/teamWindowServices";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { channelsTabShown, readTeamSpace, type TeamSpaceStatus } from "@/lib/team/teamSpace";

const TeamSpaceShown = createContext(false);

/** What the phone hub said, asked once per app run: again after it could
 * not say. */
let status: Promise<TeamSpaceStatus | undefined> | undefined;

/** How soon the hub is asked again when it could not say, doubling up to
 * `ASK_AGAIN_MAX_MS`: a backend still coming up answers within seconds, and
 * one that does not is not asked without end. */
const ASK_AGAIN_MS = 3_000;
const ASK_AGAIN_MAX_MS = 60_000;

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

function Shown({ link, hosted, children }: { link: boolean; hosted: number; children: ReactNode }) {
	const joined = useOptionalTeamChannels()?.snapshot.organizations.length ?? 0;
	const shown = channelsTabShown({ link, hosted }, joined);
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
		let again: ReturnType<typeof setTimeout> | undefined;
		let wait = ASK_AGAIN_MS;
		const ask = () => {
			clearTimeout(again);
			again = undefined;
			status ??= readTeamSpace();
			void status.then((read) => {
				if (!live) return;
				if (read === undefined) {
					// The hub could not say, or did not answer in time (a
					// backend still coming up): asked again soon, and when the
					// window is next focused. The stored tab is left as it is
					// meanwhile.
					status = undefined;
					if (again === undefined) {
						again = setTimeout(ask, wait);
						wait = Math.min(wait * 2, ASK_AGAIN_MAX_MS);
					}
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
			clearTimeout(again);
			window.removeEventListener("focus", ask);
		};
	}, []);
	const client = useMemo(() => (space?.link ? createTauriTeamClient() : undefined), [space?.link]);
	const flows = useMemo(
		() =>
			space?.link ? { join: createTauriJoinCalls(), workspace: createTauriWorkspaceCalls() } : undefined,
		[space?.link],
	);
	// The same providers whether the link is on or not, or not known yet:
	// the app under them is never mounted again when the hub's word comes.
	return (
		<TeamClientSource client={client} flows={flows} attach={attachTeamWindowServices}>
			<Shown link={space?.link === true} hosted={space?.hosted ?? 0}>
				{children}
			</Shown>
		</TeamClientSource>
	);
}
