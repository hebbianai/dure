// Development-only root for the workspace flows (#1434): the Channels view
// over its fixture, composed with the flows the way the app will compose
// them, over the in-memory stand-in for the keys, the host and the other
// person's app. `?qaTeamFlows=owner|joiner|start|unavailable|many|test`
// picks what the stand-in starts with; `&dialog=create|join|invite|waiting`
// opens a flow at once, `&settings=workspaces` opens Settings on a page, and
// `&notice=broken` shows Settings → Mobile's Start over notice. main.tsx
// mounts it under import.meta.env.DEV only.
import {
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import { PhoneConnectionNotice } from "@/components/settings/PhoneConnectionNotice";
import { SettingsDialog } from "@/components/settings/SettingsDialog";
import type { PageId } from "@/components/settings/settingsNav";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import {
	TeamFlowsDialogs,
	TeamFlowsMenuItems,
	TeamFlowsRows,
	TeamWorkspaceMain,
} from "@/components/team/flows/TeamFlowsEntry";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import {
	type TeamFlowDialog,
	useTeamFlowsView,
} from "@/lib/team/flows/flowsViewStore";
import type { TeamChannelsSnapshot } from "@/lib/team/teamModel";
import { fixtureActions } from "@/qa/teamChannels";
import { teamChannelsFixture } from "@/qa/teamChannelsFixture";
import {
	createFakeTeamFlows,
	type FakeWorkspace,
	type TeamFlowsSeed,
} from "@/qa/teamFlowsFixture";

/** What the host grants an owner on the organization and on the channels
 * they are in, besides what the Channels fixture grants a member. */
const OWNER_ACTIONS = ["member.invite", "member.confirm", "member.revoke"];
const MEMBER_ACTIONS = ["organization.read", "conversation.create", "dm.open"];

/** The fixture's person as an owner of every team organization in it. */
function asOwner(snapshot: TeamChannelsSnapshot): TeamChannelsSnapshot {
	const owned = new Set(
		snapshot.organizations
			.filter((each) => !each.personal)
			.map((each) => each.id),
	);
	return {
		...snapshot,
		organizations: snapshot.organizations.map((each) =>
			owned.has(each.id)
				? { ...each, granted: [...each.granted, ...OWNER_ACTIONS] }
				: each,
		),
		conversations: new Map(
			[...snapshot.conversations].map(([organization, list]) => [
				organization,
				owned.has(organization)
					? list.map((each) =>
							each.conversation.kind === "channel"
								? {
										...each,
										granted: [...each.granted, "conversation.member.add"],
									}
								: each,
						)
					: list,
			]),
		),
	};
}

/** At the milestone the Channels view lists team workspaces only; the
 * start seed has none yet. */
function channelsFor(seed: TeamFlowsSeed): TeamChannelsSnapshot {
	const fixture = teamChannelsFixture(
		seed === "many" ? "many" : "few",
	).snapshot;
	if (seed === "start" || seed === "joiner")
		return { ...fixture, organizations: [] };
	return asOwner({
		...fixture,
		organizations: fixture.organizations.filter((each) => !each.personal),
	});
}

function withWorkspace(
	snapshot: TeamChannelsSnapshot,
	workspace: FakeWorkspace,
): TeamChannelsSnapshot {
	if (snapshot.organizations.some((each) => each.id === workspace.id))
		return snapshot;
	return {
		...snapshot,
		organizations: [
			...snapshot.organizations,
			{
				id: workspace.id,
				name: workspace.name,
				personal: false,
				granted: workspace.owner
					? [...MEMBER_ACTIONS, ...OWNER_ACTIONS]
					: MEMBER_ACTIONS,
			},
		],
		organizationMembers: new Map(snapshot.organizationMembers).set(
			workspace.id,
			[snapshot.viewer],
		),
		conversations: new Map(snapshot.conversations).set(workspace.id, []),
	};
}

function withoutWorkspace(
	snapshot: TeamChannelsSnapshot,
	organization: string,
): TeamChannelsSnapshot {
	return {
		...snapshot,
		organizations: snapshot.organizations.filter(
			(each) => each.id !== organization,
		),
	};
}

function startDialog(
	value: string | null,
	organization: string | undefined,
): TeamFlowDialog | null {
	if (value === "create") return { kind: "create" };
	if (value === "join") return { kind: "join" };
	if (organization && value === "invite")
		return { kind: "invite", organization };
	if (organization && value === "waiting")
		return { kind: "waiting", organization };
	return null;
}

export function TeamFlowsQaRoot({
	seed,
	dialog,
	settings,
	notice,
}: {
	seed: TeamFlowsSeed;
	dialog: string | null;
	/** A Settings page to open at once, as the app's Sidebar would. */
	settings: string | null;
	/** `broken`: Settings → Mobile's notice whose action is Start over. */
	notice: string | null;
}) {
	const [settingsPage, setSettingsPage] = useState<string | undefined>(
		settings ?? undefined,
	);
	const [settingsOpen, setSettingsOpen] = useState(settings !== null);
	// The app's Sidebar owns Settings; here the root answers its bus.
	useEffect(
		() =>
			onOpenSettings((page) => {
				setSettingsPage(page);
				setSettingsOpen(true);
			}),
		[],
	);
	const [snapshot, setSnapshot] = useState(() => channelsFor(seed));
	const current = useRef(snapshot);
	current.current = snapshot;
	const actions = useMemo(
		() => fixtureActions(() => current.current, setSnapshot),
		[],
	);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	const fake = useMemo(
		() =>
			createFakeTeamFlows(seed, {
				onWorkspace: (workspace) => {
					setSnapshot((now) => withWorkspace(now, workspace));
					useChannelsView.getState().selectOrganization(workspace.id);
				},
				onGone: (organization) =>
					setSnapshot((now) => withoutWorkspace(now, organization)),
			}),
		[seed],
	);
	const flows = useSyncExternalStore(fake.subscribe, fake.getSnapshot);
	const flowsSource = useMemo(
		() => ({ snapshot: flows, actions: fake.actions }),
		[flows, fake],
	);
	useLayoutEffect(() => {
		const first = current.current.organizations[0]?.id;
		if (first) useChannelsView.getState().selectOrganization(first);
		const open = startDialog(dialog, first);
		if (open) useTeamFlowsView.getState().open(open);
	}, [dialog]);
	return (
		<TeamChannelsProvider source={source}>
			<TeamFlowsProvider source={flowsSource}>
				<div
					data-qa-team-flows={seed}
					className="flex h-screen min-h-0 bg-sidebar p-2 pl-0"
				>
					<TeamChannelsPane
						className="w-64 shrink-0 pt-1"
						menu={<TeamFlowsMenuItems />}
						rows={<TeamFlowsRows />}
					/>
					<main className="pane-card-surface relative flex min-w-0 flex-1 overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane">
						<TeamWorkspaceMain />
					</main>
				</div>
				<TeamFlowsDialogs />
				{notice === "broken" && (
					<div className="fixed right-6 bottom-6 w-[420px]">
						<PhoneConnectionNotice
							notice={{
								cause: "broken",
								reason: "QA: the hub identity no longer opens",
							}}
						/>
					</div>
				)}
				{settingsOpen && (
					<SettingsDialog
						initialPage={settingsPage as PageId | undefined}
						onClose={() => setSettingsOpen(false)}
					/>
				)}
			</TeamFlowsProvider>
		</TeamChannelsProvider>
	);
}
