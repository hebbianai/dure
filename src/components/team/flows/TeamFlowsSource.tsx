import {
	type ReactNode,
	useCallback,
	useEffect,
	useMemo,
	useRef,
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

const NOTHING = () => () => {};
const NO_STATE = () => undefined;

/** The workspace flows over the device client and this computer's hub,
 * for Settings → Workspaces and the Channels view's menus: the join half
 * and the workspace half, with the workspaces and people the Channels
 * view's store reads. A change to who is in reads them again there, keeping
 * what is held.
 *
 * Without a store or calls it gives nothing, and the provider stays: what
 * is under it is never mounted again when they come. */
export function TeamFlowsSource({
	store,
	calls,
	children,
}: {
	store?: TeamClientStore;
	calls?: TeamFlowsCalls;
	children: ReactNode;
}) {
	// The join half reads again on timers, which end with it: it is made
	// for each mount, so a remount never meets one already ended.
	const joinCalls = calls?.join;
	const [join, setJoin] = useState<JoinFlows>();
	useEffect(() => {
		if (!joinCalls) {
			setJoin(undefined);
			return;
		}
		const made = createJoinFlows(joinCalls);
		setJoin(made);
		void made.refreshJoins();
		return () => made.dispose();
	}, [joinCalls]);
	const workspaceCalls = calls?.workspace;
	// The store now: what the hub hosts stays listed while another comes.
	const current = useRef(store);
	current.current = store;
	const half = useMemo(
		() =>
			workspaceCalls &&
			createWorkspaceHalf(workspaceCalls, (organization) => void current.current?.refresh(organization)),
		[workspaceCalls],
	);
	useEffect(() => {
		if (store) void half?.refresh();
	}, [half, store]);

	const joined = useSyncExternalStore(
		useCallback(
			(listener: () => void) => join?.subscribe(listener) ?? (() => {}),
			[join],
		),
		useCallback((): JoinSnapshot | undefined => join?.getSnapshot(), [join]),
	);
	const hosting = useSyncExternalStore(
		half?.subscribe ?? NOTHING,
		half?.getSnapshot ?? NO_STATE,
	);
	const state = useSyncExternalStore(
		store?.subscribe ?? NOTHING,
		store?.getState ?? NO_STATE,
	);
	const workspaces = useMemo(
		() =>
			state
				? flowsWorkspaces(state.workspaces, hosting?.hosted).map((workspace) => ({
						...workspace,
						stranded: hosting?.forgettable.get(workspace.id),
					}))
				: [],
		[state, hosting?.forgettable, hosting?.hosted],
	);

	// A join that ended in a workspace the store does not hold yet: the
	// workspaces are listed again, once for each join.
	const reached = useRef(new Set<string>());
	const held = state?.workspaces;
	useEffect(() => {
		if (!store || !joined || !held) return;
		const fresh = joined.joins.filter(
			(each) =>
				each.progress.stage === "joined" &&
				!held.has(each.progress.organization) &&
				!reached.current.has(each.id),
		);
		if (fresh.length === 0) return;
		for (const each of fresh) reached.current.add(each.id);
		void store.refresh();
	}, [store, joined, held]);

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
		() =>
			join && half && store
				? {
						...join.actions,
						...half.actions,
						// Someone admitted is in: the workspace's people are read again.
						admit: async (organization, principal) => {
							const admitted = await join.actions.admit(
								organization,
								principal,
							);
							if (admitted.taken) void store.refresh(organization);
							return admitted;
						},
					}
				: undefined,
		[join, half, store],
	);
	const snapshot = useMemo<TeamFlowsSnapshot | undefined>(
		() =>
			joined && hosting && state
				? { ...joined, ...hosting, workspaces, ready: state.read }
				: undefined,
		[joined, hosting, state, workspaces],
	);
	const source = useMemo(
		() =>
			snapshot && actions && join
				? { snapshot, actions, followWaiting: join.followWaiting }
				: null,
		[snapshot, actions, join],
	);
	return <TeamFlowsProvider source={source}>{children}</TeamFlowsProvider>;
}
