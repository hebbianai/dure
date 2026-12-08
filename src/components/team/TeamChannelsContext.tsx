import { createContext, type ReactNode, useContext } from "react";
import type { TeamChannelsSource } from "@/lib/team/teamModel";

const TeamChannelsContext = createContext<TeamChannelsSource | null>(null);

/** Whoever holds the organization gives the Channels view what it shows
 * and what it may ask: the fixture in development, the backend's team
 * contract once it is wired. The view's components read only this. */
export function TeamChannelsProvider({
	source,
	children,
}: {
	source: TeamChannelsSource;
	children: ReactNode;
}) {
	return (
		<TeamChannelsContext.Provider value={source}>
			{children}
		</TeamChannelsContext.Provider>
	);
}

export function useTeamChannels(): TeamChannelsSource {
	const source = useContext(TeamChannelsContext);
	if (!source) throw new Error("The Channels view needs a TeamChannelsProvider");
	return source;
}
