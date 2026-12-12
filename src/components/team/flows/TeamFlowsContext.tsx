import {
	createContext,
	type ReactNode,
	useCallback,
	useContext,
	useEffect,
	useRef,
	useState,
} from "react";
import type { TeamFlowsSource } from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import type { OrganizationId, TeamNotice, TeamOutcome } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

const TeamFlowsContext = createContext<TeamFlowsSource | null>(null);

/** Whoever holds the keys gives the workspace flows what they show and
 * what they may ask: a fake in development, the app's Rust side once it is
 * wired. The flows' components read only this and the Channels view's own
 * source. */
export function TeamFlowsProvider({
	source,
	children,
}: {
	/** None until there is one: the tree under it stays as it is. */
	source: TeamFlowsSource | null;
	children: ReactNode;
}) {
	return (
		<TeamFlowsContext.Provider value={source}>
			{children}
		</TeamFlowsContext.Provider>
	);
}

/** The flows' source where one is mounted, else null: surfaces outside the
 * Channels view (Settings) show their team parts only when it is. */
export function useOptionalTeamFlows(): TeamFlowsSource | null {
	return useContext(TeamFlowsContext);
}

/** Keeps who waits in `organization` read while the calling screen shows
 * it: from when it shows until it hides, or shows another. Nothing for no
 * organization, or where the source has no host to ask. */
export function useFollowWaiting(organization: OrganizationId | undefined) {
	const follow = useContext(TeamFlowsContext)?.followWaiting;
	useEffect(
		() => (organization && follow ? follow(organization) : undefined),
		[follow, organization],
	);
}

export function useTeamFlows(): TeamFlowsSource {
	const source = useContext(TeamFlowsContext);
	if (!source) throw new Error("The workspace flows need a TeamFlowsProvider");
	return source;
}

/** One request at a time from a form or a row: busy while it runs (an OS
 * prompt may be up), then either what it gave or the reason it was not
 * done, shown in place. A second request while one runs is not sent.
 * `holds` keeps the dialog open until it answers, for a request whose
 * answer lives only there (`flowsViewStore`'s `held`). */
export function useFlowRequest({ holds = false }: { holds?: boolean } = {}) {
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const running = useRef(false);
	const run = useCallback(
		async <Taken extends object>(
			request: () => Promise<TeamOutcome<Taken>>,
			onTaken?: (taken: Taken) => void,
		) => {
			if (running.current) return;
			running.current = true;
			const held = holds ? useTeamFlowsView.getState().hold() : null;
			setBusy(true);
			setNotice(undefined);
			const outcome = await settle(request);
			running.current = false;
			useTeamFlowsView.getState().release(held);
			setBusy(false);
			if (outcome.taken) onTaken?.(outcome);
			else setNotice(outcome.notice);
		},
		[holds],
	);
	return { busy, notice, run };
}
