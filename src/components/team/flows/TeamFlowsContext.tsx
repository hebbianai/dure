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
import type { TeamNotice, TeamOutcome } from "@/lib/team/teamModel";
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
	source: TeamFlowsSource;
	children: ReactNode;
}) {
	return (
		<TeamFlowsContext.Provider value={source}>
			{children}
		</TeamFlowsContext.Provider>
	);
}

export function useTeamFlows(): TeamFlowsSource {
	const source = useContext(TeamFlowsContext);
	if (!source) throw new Error("The workspace flows need a TeamFlowsProvider");
	return source;
}

/** One request at a time from a form or a row: busy while it runs (an OS
 * prompt may be up), then either what it gave or the reason it was not
 * done, shown in place. A second request while one runs is not sent, and
 * the dialog stays open until it answers (`flowsViewStore`'s `pending`). */
export function useFlowRequest() {
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	/** Lets the dialog go once for the request under way, if any. */
	const release = useRef<(() => void) | null>(null);
	// A row can go before its request answers (an admitted person leaves the
	// list as the host takes them); it still lets its dialog go, and what the
	// request answers still reaches whoever asked.
	useEffect(() => () => release.current?.(), []);
	const run = useCallback(
		async <Taken extends object>(
			request: () => Promise<TeamOutcome<Taken>>,
			onTaken?: (taken: Taken) => void,
		) => {
			if (release.current) return;
			let held = true;
			const done = () => {
				if (!held) return;
				held = false;
				useTeamFlowsView.getState().end();
			};
			release.current = done;
			useTeamFlowsView.getState().begin();
			setBusy(true);
			setNotice(undefined);
			const outcome = await settle(request);
			release.current = null;
			done();
			setBusy(false);
			if (outcome.taken) onTaken?.(outcome);
			else setNotice(outcome.notice);
		},
		[],
	);
	return { busy, notice, setNotice, run };
}
