import { createContext, type ReactNode, useContext, useEffect, useMemo, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { createTauriTeamClient } from "@/lib/team/client/tauriTeamClient";
import { channelsTabShown, readTeamSpace, type TeamSpaceStatus } from "@/lib/team/teamSpace";

const TeamSpaceShown = createContext(false);

/** What the phone hub said, asked once per app run. */
let status: Promise<TeamSpaceStatus> | undefined;

/** Whether the Channels tab shows, under the app's team space root. */
export function useChannelsTabShown(): boolean {
	return useContext(TeamSpaceShown);
}

function Shown({ hosted, children }: { hosted: number; children: ReactNode }) {
	const { snapshot } = useTeamChannels();
	const shown = channelsTabShown({ link: true, hosted }, snapshot.organizations.length);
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
		status ??= readTeamSpace();
		void status.then((read) => live && setSpace(read));
		return () => {
			live = false;
		};
	}, []);
	const client = useMemo(() => (space?.link ? createTauriTeamClient() : undefined), [space?.link]);
	if (!space?.link || !client) return children;
	return (
		<TeamClientSource client={client}>
			<Shown hosted={space.hosted}>{children}</Shown>
		</TeamClientSource>
	);
}
