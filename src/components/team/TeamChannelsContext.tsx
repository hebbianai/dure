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
	/** None until there is one: the tree under it stays as it is. */
	source: TeamChannelsSource | null;
	children: ReactNode;
}) {
	return (
		<TeamChannelsContext.Provider value={source}>
			{children}
		</TeamChannelsContext.Provider>
	);
}

/** The Channels view's source where one is given, else null. */
export function useOptionalTeamChannels(): TeamChannelsSource | null {
	return useContext(TeamChannelsContext);
}

export function useTeamChannels(): TeamChannelsSource {
	const source = useContext(TeamChannelsContext);
	if (!source) throw new Error("The Channels view needs a TeamChannelsProvider");
	return source;
}
