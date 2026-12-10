import {
	type ReactNode,
	useCallback,
	useEffect,
	useMemo,
	useState,
	useSyncExternalStore,
} from "react";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
} from "@/lib/team/flows/flowsModel";
import {
	createJoinFlows,
	type JoinFlows,
	type TeamJoinCalls,
} from "@/lib/team/flows/joinFlows";
import {
	createWorkspaceHalf,
	flowsWorkspaces,
	type TeamWorkspaceCalls,
} from "@/lib/team/flows/workspaceHalf";

/** The calls the workspace flows make: the join half's and the workspace
 * half's. */
export interface TeamFlowsCalls {
	join: TeamJoinCalls;
	workspace: TeamWorkspaceCalls;
}

type JoinSnapshot = ReturnType<JoinFlows["getSnapshot"]>;

/** The workspace flows over the device client and this computer's hub,
 * for Settings → Workspaces and the Channels view's menus: the join half
 * and the workspace half, with the workspaces and people the Channels
 * view's store reads. A change to who is in reads them again there. */
export function TeamFlowsSource({
	store,
	calls,
	children,
}: {
	store: TeamClientStore;
	calls: TeamFlowsCalls;
	children: ReactNode;
}) {
	// The join half reads again on timers, which end with it: it is made
	// for each mount, so a remount never meets one already ended.
	const [join, setJoin] = useState<JoinFlows>();
	useEffect(() => {
		const made = createJoinFlows(calls.join);
		setJoin(made);
		void made.refreshJoins();
		return () => made.dispose();
	}, [calls.join]);
	const half = useMemo(
		() => createWorkspaceHalf(calls.workspace, () => void store.start()),
		[calls.workspace, store],
	);
	useEffect(() => {
		void half.refresh();
	}, [half]);

	const joined = useSyncExternalStore(
		useCallback(
			(listener: () => void) => join?.subscribe(listener) ?? (() => {}),
			[join],
		),
		useCallback((): JoinSnapshot | undefined => join?.getSnapshot(), [join]),
	);
	const hosting = useSyncExternalStore(half.subscribe, half.getSnapshot);
	const state = useSyncExternalStore(store.subscribe, store.getState);
	const workspaces = useMemo(
		() =>
			flowsWorkspaces(state.workspaces).map((workspace) => ({
				...workspace,
				forgettable: hosting.forgettable.includes(workspace.id),
			})),
		[state.workspaces, hosting.forgettable],
	);

	// The invites and waiting joins of each workspace this person owns and
	// manages, read as it comes.
	const owned = workspaces
		.filter((workspace) => workspace.role === "owner" && workspace.manages)
		.map((workspace) => workspace.id)
		.join("\n");
	useEffect(() => {
		if (!join) return;
		for (const organization of owned ? owned.split("\n") : [])
			void join.refreshWorkspace(organization);
	}, [join, owned]);

	const actions = useMemo<TeamFlowsActions | undefined>(
		() => (join ? { ...join.actions, ...half.actions } : undefined),
		[join, half],
	);
	const snapshot = useMemo<TeamFlowsSnapshot | undefined>(
		() => (joined ? { ...joined, ...hosting, workspaces } : undefined),
		[joined, hosting, workspaces],
	);
	const source = useMemo(
		() =>
			snapshot && actions && join
				? { snapshot, actions, followWaiting: join.followWaiting }
				: undefined,
		[snapshot, actions, join],
	);
	if (!source) return children;
	return <TeamFlowsProvider source={source}>{children}</TeamFlowsProvider>;
}
