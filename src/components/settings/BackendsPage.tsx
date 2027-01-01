import { Pencil, RefreshCw } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { BackendCommandMessages } from "@/components/settings/BackendCommandMessages";
import { BackendLaunchFeatures } from "@/components/settings/BackendLaunchFeatures";
import { BackendRecoverySummary } from "@/components/settings/BackendRecoverySummary";
import {
	BackendMessages,
	type ClientLinkConsentsRead,
	useClientLinkConsents,
} from "@/components/settings/BackendMessages";
import { BackendRelays } from "@/components/settings/BackendRelays";
import { BackendRemovalPausedSchedules } from "@/components/settings/BackendRemovalPausedSchedules";
import {
	KeptBackendNote,
	LeaveButton,
	NotForgotten,
	RemovalLines,
	RemovalNotBegun,
	SchedulesStillPaused,
} from "@/components/settings/BackendRemovalLines";
import {
	BackendForgetDialog,
	BackendRemoveDialog,
} from "@/components/settings/BackendRemoveDialog";
import {
	StepLine,
	WaitingLine,
} from "@/components/settings/BackendRowLine";
import {
	ACTION_UI,
	actionLine,
	nextStep,
} from "@/components/settings/backendRowSteps";
import { FailedRunDetails } from "@/components/settings/BackendRefusal";
import { BackendSetupDialog } from "@/components/settings/BackendSetupDialog";
import { PageTitle } from "@/components/settings/PageTitle";
import { ServerIdLine, useServerIds } from "@/components/common/ServerIds";
import {
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { ThisComputerRow } from "@/components/settings/ThisComputerRow";
import {
	useAgentNameBySession,
	useBackendsPageState,
} from "@/components/settings/useBackendsPageState";
import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { t } from "@/lib/i18n";
import {
	type BackendAction,
	type BackendActionRun,
	hostRunKey,
	needsHostKeys,
	offeredBackendAction,
	shownBackendAction,
	shownBackendStatusKind,
	startBackendAction,
	startBackendPinAgain,
	useBackendActionStore,
	useBackendHostRequestStore,
} from "@/lib/platform/backendActions";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendHostRow,
	type HostSetup,
	type HostSetupNote,
	rowProfileId,
} from "@/lib/platform/backendHostRows";
import {
	type BackendRemoval,
	backendRemoval,
	type BackendRemovalRun,
	forgetNotBegunRemoval,
	mayFinishByItself,
	shownBackendRemoval,
	useBackendRemovalStore,
} from "@/lib/platform/backendRemoval";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { momentLabel } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";
import type { Provider, SshHostConfig } from "@/types";
import { LINGERING_FIX_COMMAND } from "../../../cli/lib/host-lingering.mjs";

/** Settings → Servers: every SSH backend this app reaches and how it stands
 * against this app (#1751), named after the SSH Host it is the backend of,
 * then every Host without one (#1949). The title bar warns about a replaced
 * or an outdated one; this page also says which have an update, can't be
 * reached, or pin no host key (#2232). It sets one up on a Host, updates one
 * on an older release to this app's, pins one another generation replaced
 * again (#1932), and pins one that pins no host key again, once the person
 * accepts its Host's key on the card (#2232); one that reports an ID this app
 * hasn't pinned gets none of the person's answers until they confirm it
 * (#3460); one another computer updated
 * was pinned again by itself and says so, or says which check kept it from
 * that (#1995). Each says
 * whether its agents may message this computer's agents, and turns that on
 * or off, and which other backend's agents they may message through this
 * computer (#1799). Each also has its own launch features, such as Code
 * Mode (#2263). A row also offers to remove its backend, and to forget it here
 * when it can't be reached or is gone (#2245). This computer comes first while
 * an older backend keeps this app's own from taking over (#1995). */
export function BackendsPage({
	onClose,
	shown,
	removal = backendRemoval,
	onOpenAccounts,
}: {
	onClose: () => void;
	/** The backend profile whose row the person was sent to, if any. */
	shown?: string;
	removal?: BackendRemoval;
	/** Navigates to Settings → Accounts focused on this backend and provider. */
	onOpenAccounts?: (backendId: string, provider?: Provider) => void;
}) {
	const { rows, backends, catalog, phones, settled, appVersion } = useBackendsPageState();
	// Once, when the rows are final: they go on changing while the person does
	// something else here, such as setting that backend up.
	const sentTo = shown !== undefined && settled ? rowOf(shown, rows) : undefined;
	const arrivedAt = useRef<string | undefined>(undefined);
	useEffect(() => {
		if (sentTo === undefined || arrivedAt.current === shown) return;
		arrivedAt.current = shown;
		const row = document.querySelector<HTMLElement>(sentTo);
		row?.scrollIntoView({ block: "center" });
		// So the keyboard goes on from there.
		row?.focus({ preventScroll: true });
	}, [sentTo, shown]);
	const serverIds = useServerIds(backends);
	const consents = useClientLinkConsents();
	const { reload } = consents;
	// While an older backend is in this computer's way, nothing here can read
	// what its own backend holds. Its row says why; the others don't repeat it.
	const inTheWay = usePreviousBackendStore(
		(state) => state.shown.backend !== null || state.shown.updatingData,
	);
	const read: ClientLinkConsentsRead =
		inTheWay && consents.read.kind === "unreadable"
			? { kind: "reading" }
			: consents.read;
	const [editing, setEditing] = useState<SshHostConfig | null>(null);
	const [settingUp, setSettingUp] = useState<{
		readonly host: SshHostConfig;
		readonly profileId: string;
	} | null>(null);
	const [leaving, setLeaving] = useState<{
		readonly ask: "remove" | "forget";
		readonly backend: BackendStatus;
		readonly name: string;
		/** The registered Host it serves, if any. */
		readonly hostId: string | undefined;
	} | null>(null);
	const agentName = useAgentNameBySession();
	const startLeaving = (
		ask: "remove" | "forget",
		backend: BackendStatus,
		host: SshHostConfig | undefined,
	) => {
		// What it says of a try that changed nothing is over with the next one.
		forgetNotBegunRemoval(backend.profileId);
		setLeaving({
			ask,
			backend,
			name: host?.name ?? backend.profileId,
			hostId: host?.id,
		});
	};
	// Add Host asks for the confirmation of the Host it just added, and the
	// question about removing a Host for the one that removes its backend, once
	// the rows say whether that Host has one.
	const asked = useBackendHostRequestStore((state) => state.request);
	useEffect(() => {
		if (asked === null || !settled) return;
		const row = rows.find((candidate) => candidate.host?.id === asked.hostId);
		if (asked.ask === "setup") {
			if (row?.kind === "host" && row.setup.kind === "offer")
				setSettingUp({ host: row.host, profileId: row.setup.profileId });
		} else {
			const its = row && backends.find(({ profileId }) => profileId === rowProfileId(row));
			// One that nobody can look at any more can only be forgotten here.
			if (its)
				startLeaving(canBeLookedAt(its.kind) ? "remove" : "forget", its, row?.host);
		}
		useBackendHostRequestStore.setState({ request: null });
	}, [asked, backends, rows, settled]);
	// One that served no Host has no row to say that it is gone.
	const runs = useBackendRemovalStore((state) => state.runs);
	const removedAlone = Object.entries(runs).filter(
		([profileId, run]) =>
			run.phase === "done" &&
			!rows.some(
				(row) =>
					(row.kind === "backend" && row.backend.profileId === profileId) ||
					(row.host !== undefined && row.host.id === run.hostId),
			),
	);
	/** The title of a backend's row, or of its Host's where the backend is gone. */
	const nameOf = (profileId: string) =>
		rows.find((row) => rowProfileId(row) === profileId)?.host?.name ?? profileId;
	return (
		<>
			<div data-backend-section>
				<PageTitle title={t("settings.nav.servers")} desc={t("settings.backends.description")} />
			</div>
			<SettingsSection first>
				<ThisComputerRow />
				{rows.length === 0 ? (
					// The last words of the last backend's removal say it all.
					removedAlone.length === 0 && (
						<p className="text-xs text-muted-foreground">
							{t("settings.backends.empty")}
						</p>
					)
				) : (
					rows.map((row) =>
						row.kind === "backend" ? (
							<BackendRow
								key={row.backend.profileId}
								title={nameOf(row.backend.profileId)}
								backend={row.backend}
								host={row.host}
								appVersion={appVersion}
								onKeyCard={onClose}
								onEdit={() => row.host && setEditing(row.host)}
								onLeave={(ask) => startLeaving(ask, row.backend, row.host)}
								onLookAgain={() => removal.lookAgain(row.backend.profileId)}
							>
								{serverIds.notices
									.filter(({ profileId }) => profileId === row.backend.profileId)
									.map((notice) => (
										<ServerIdLine
											key={notice.profileId}
											notice={notice}
											server={nameOf(notice.profileId)}
											nameOf={nameOf}
											onAnswered={serverIds.readAgain}
										/>
									))}
								{/* Its agents can't be reached while its profile must
								    be pinned again, and one that is gone has none:
								    nothing to let them message. */}
								{!mustPinAgain(row.backend) && row.backend.kind !== "gone" && (
									<>
										<BackendMessages
											backend={row.backend}
											read={read}
											nameOf={nameOf}
											onChanged={reload}
										/>
										<BackendRelays
											backend={row.backend}
											backends={backends}
											read={read}
											onChanged={reload}
										/>
										<BackendRemovalPausedSchedules backend={row.backend} />
									</>
								)}
								{/* One switch for every Host of the backend, so only
								    while the profiles that say so can be read. */}
								{phones.length > 0 && catalog.kind === "read" && row.backend.kind !== "gone" && (
									<BackendCommandMessages
										profileId={row.backend.profileId}
										known={catalog.profiles}
										rows={rows}
										nameOf={nameOf}
										phones={phones}
									/>
								)}
								<BackendLaunchFeatures
									backend={row.backend}
									name={nameOf(row.backend.profileId)}
								/>
								<BackendRecoverySummary
									backend={row.backend}
									onOpenAccounts={onOpenAccounts}
								/>
							</BackendRow>
						) : (
							<HostRow
								key={row.host.id}
								host={row.host}
								setup={row.setup}
								onSetUp={(profileId) =>
									setSettingUp({ host: row.host, profileId })
								}
								onEdit={() => setEditing(row.host)}
								onLeave={onClose}
								onForget={(backend) =>
									startLeaving("forget", backend, row.host)
								}
								onContinue={(backend) =>
									startLeaving("remove", backend, row.host)
								}
								onLookAgain={removal.lookAgain}
								backend={backends.find(
									({ profileId }) => profileId === rowProfileId(row),
								)}
							/>
						),
					)
				)}
				{removedAlone.map(([profileId, run]) => (
					<div
						key={profileId}
						data-backend-removed={profileId}
						className="flex flex-col gap-2"
					>
						<SettingRow title={profileId}>{null}</SettingRow>
						{run.phase !== "kept" && <RemovalLines run={run} />}
					</div>
				))}
			</SettingsSection>
			{leaving?.ask === "remove" && (
				<BackendRemoveDialog
					name={leaving.name}
					profileId={leaving.backend.profileId}
					hostId={leaving.hostId}
					version={
						"version" in leaving.backend ? leaving.backend.version : null
					}
					removal={removal}
					agentName={agentName}
					onUpdate={() => {
						void startBackendAction(leaving.backend, "update");
						setLeaving(null);
					}}
					onForget={() => setLeaving({ ...leaving, ask: "forget" })}
					onClose={() => setLeaving(null)}
				/>
			)}
			{leaving?.ask === "forget" && (
				<BackendForgetDialog
					name={leaving.name}
					gone={leaving.backend.kind === "gone"}
					isHost={leaving.hostId !== undefined}
					onConfirm={() => removal.forget(leaving.backend.profileId)}
					onClose={() => setLeaving(null)}
				/>
			)}
			{editing && (
				<AddSshHostDialog existing={editing} onClose={() => setEditing(null)} />
			)}
			{settingUp && (
				<BackendSetupDialog
					host={settingUp.host}
					profileId={settingUp.profileId}
					appVersion={appVersion}
					onClose={() => setSettingUp(null)}
					onKeyCard={() => {
						setSettingUp(null);
						onClose();
					}}
				/>
			)}
		</>
	);
}

/** The selector of the row for the backend profile `profileId`: its own, or the
 * row of its Host where the backend is gone. */
function rowOf(profileId: string, rows: readonly BackendHostRow[]): string | undefined {
	const row = rows.find((candidate) => rowProfileId(candidate) === profileId);
	if (!row) return undefined;
	return row.kind === "backend"
		? `[data-backend-row="${CSS.escape(profileId)}"]`
		: `[data-backend-host-row="${CSS.escape(row.host.id)}"]`;
}

/** Whether a backend can be used here only once its profile is pinned again:
 * another generation replaced it, or the profile pins no host key. */
const mustPinAgain = ({ kind }: BackendStatus) =>
	kind === "replaced" || kind === "notPinned";

/** A row's status word and the action it offers. */
function RowControls({
	status,
	warns,
	action,
	running,
	onAct,
	instead,
}: {
	/** The row's state word; none while its action's own words say it. */
	status: string | null;
	warns: boolean;
	action: BackendAction | null;
	running: boolean;
	onAct: (action: BackendAction) => void;
	/** Another control in the action's place. */
	instead?: ReactNode;
}) {
	const ui = action && !instead ? ACTION_UI[action] : null;
	return (
		<span className="flex items-center gap-2.5">
			{status !== null && (
				<span
					role="status"
					className={cn(
						"text-xs",
						warns ? "font-medium text-status-warn" : "text-muted-foreground",
					)}
				>
					{status}
				</span>
			)}
			{action && ui && (
				// Legible while it runs, as a dimmed control reads as gone;
				// the store ignores a second press.
				<Button
					size="sm"
					variant={warns ? "default" : "outline"}
					className="aria-busy:pointer-events-none"
					aria-busy={running}
					aria-disabled={running}
					onClick={() => {
						if (!running) onAct(action);
					}}
				>
					{running ? <DureLoader decorative /> : <ui.icon className="size-3" />}
					{t(running ? ui.busy : ui.label)}
				</Button>
			)}
			{instead}
		</span>
	);
}

/** Whether the server of a backend can be asked what removing it would do: one
 * that is gone has nothing left to ask, and without a pinned key nobody can
 * look. */
const canBeLookedAt = (kind: BackendStatus["kind"]) =>
	kind !== "gone" && kind !== "notPinned";

/** The next step of a removal that stopped: to go on with it, or to look at the
 * server once more while that may still finish by itself. */
function StoppedButton({
	run,
	onContinue,
	onLookAgain,
}: {
	run: BackendRemovalRun;
	onContinue: () => void;
	onLookAgain: () => Promise<void>;
}) {
	const [looking, setLooking] = useState(false);
	if (!mayFinishByItself(run))
		return (
			<Button size="sm" variant="outline" onClick={onContinue}>
				{t("settings.backends.remove.goOn")}
			</Button>
		);
	return (
		<Button
			size="sm"
			variant="outline"
			className="aria-busy:pointer-events-none"
			aria-busy={looking}
			aria-disabled={looking}
			onClick={() => {
				if (looking) return;
				setLooking(true);
				void onLookAgain().finally(() => setLooking(false));
			}}
		>
			{looking ? <DureLoader decorative /> : <RefreshCw className="size-3" />}
			{t("settings.backends.remove.lookAgain")}
		</Button>
	);
}

function BackendRow({
	title,
	backend,
	host,
	appVersion,
	onKeyCard,
	onEdit,
	onLeave,
	onLookAgain,
	children,
}: {
	/** The Host it is the backend of, or its profile when it serves none. */
	title: string;
	backend: BackendStatus;
	/** The registered Host it is the backend of, if any. */
	host: SshHostConfig | undefined;
	appVersion: string | undefined;
	/** The Host's key waits on its card, with its fingerprint: Settings
	 * gives way to it. */
	onKeyCard: () => void;
	onEdit: () => void;
	/** Asks before removing the backend, or forgetting it here. */
	onLeave: (ask: "remove" | "forget") => void;
	/** Reads the server of its removal once more. */
	onLookAgain: () => Promise<void>;
	/** What the row says below its status, such as its messages line. */
	children?: ReactNode;
}) {
	const { remote } = backend;
	const run = shownBackendAction(
		backend,
		useBackendActionStore((state) => state.runs[backend.profileId]),
	);
	const kind = shownBackendStatusKind(backend, run);
	// A backend being checked anew has no release to show yet.
	const version =
		kind !== "checking" && "version" in backend ? backend.version : null;
	const latest = useBackendRemovalStore((state) =>
		shownBackendRemoval(backend, state.runs[backend.profileId]),
	);
	// A backend that goes on after a removal has its own words again.
	const removal = latest?.phase === "kept" ? undefined : latest;
	const step = removal
		? null
		: (actionLine(run, remote?.user ?? "") ?? nextStep(backend, appVersion));
	const unreachable =
		kind === "unreachable" && !removal && run?.phase !== "running";
	/** What its foot offers. One that can't be reached can be forgotten here, and
	 * a server that answers while its backend doesn't can still be cleaned up. */
	const ways: readonly ("remove" | "forget")[] =
		// One that couldn't be taken out here with its backend.
		removal?.phase === "done" &&
		removal.profilesLeft.includes(backend.profileId)
			? ["forget"]
			: removal || kind === "checking" || run?.phase === "running"
				? []
				: !canBeLookedAt(kind)
					? ["forget"]
					: unreachable
						? ["remove", "forget"]
						: ["remove"];
	// The row that warns is the call to action: the backend lacks what this
	// app needs, or can't be used here until it is pinned again.
	const warns =
		kind === "outdated" || kind === "replaced" || kind === "notPinned";
	const fromHost = host !== undefined && needsHostKeys(run);
	// Pin again… asks about the key of the Host the profile is linked to, so
	// only that Host's row offers it.
	const linkedHost =
		fromHost || (backend.kind === "notPinned" && host?.id === backend.hostId)
			? host
			: undefined;
	const offered = fromHost ? "pinAgain" : offeredBackendAction(backend, run);
	const action = offered === "pinAgain" && !linkedHost ? null : offered;
	return (
		<div
			data-backend-row={backend.profileId}
			tabIndex={-1}
			data-status={kind}
			data-action={run?.action}
			data-action-phase={run?.phase}
			className="@container flex flex-col gap-2"
		>
			<SettingRow
				title={title}
				wrapsNarrow
				desc={
					<span className="flex flex-col gap-1.5">
						{(version || remote) && (
							<span className="flex min-w-0 flex-wrap gap-x-1.5 font-mono">
								{version && (
									<span>{t("settings.backends.release", { version })}</span>
								)}
								{version && remote && <span aria-hidden>·</span>}
								{remote && (
									<span className="min-w-0">
										<KeepWhole
											text={`${remote.user}@${remote.host}:${remote.port}`}
											name={`${remote.host}:${remote.port}`}
											// On its own line when it doesn't fit beside the
											// user, and broken only when no line holds it.
											className="inline-block max-w-full whitespace-normal wrap-anywhere"
										/>
									</span>
								)}
							</span>
						)}
						{backend.updatedElsewhere && (
							<span data-updated-elsewhere>
								{t("settings.backends.updatedElsewhere", {
									version: backend.updatedElsewhere.release,
									when: momentLabel(backend.updatedElsewhere.atMs, Date.now()),
								})}
							</span>
						)}
					</span>
				}
			>
				<RowControls
					// While it is removed, once that stopped, and while it waits, its
					// line says it.
					status={
						removal || kind === "waiting"
							? null
							: t(`settings.backends.status.${kind}`)
					}
					warns={warns}
					action={removal ? null : action}
					instead={
						removal?.phase === "stopped" ? (
							<StoppedButton
								run={removal}
								onContinue={() => onLeave("remove")}
								onLookAgain={onLookAgain}
							/>
						) : unreachable && !fromHost ? (
							<Button
								size="sm"
								variant="outline"
								onClick={() => recheckBackends()}
							>
								<RefreshCw className="size-3" />
								{t("settings.backends.remove.tryAgain")}
							</Button>
						) : undefined
					}
					running={run?.phase === "running"}
					onAct={(action) => {
						if (action === "pinAgain") {
							if (linkedHost)
								void startBackendPinAgain(backend, linkedHost, onKeyCard);
						} else if (action !== "setup")
							void startBackendAction(backend, action);
					}}
				/>
			</SettingRow>
			<RemovalNotBegun profileId={backend.profileId} />
			<SchedulesStillPaused profileId={backend.profileId} />
			{removal && <RemovalLines run={removal} />}
			{latest?.phase === "kept" && (
				<KeptBackendNote profileId={backend.profileId} lost={latest.lost} />
			)}
			{step && <StepLine step={step} />}
			{!removal && !step && backend.kind === "waiting" && kind === "waiting" && (
				<WaitingLine backend={backend} server={title} />
			)}
			{!removal && (
				<FailedRunDetails
					run={run}
					host={host && { id: host.id, onEdit, onLeave: onKeyCard }}
				/>
			)}
			{!removal && children}
			<NotForgotten profileId={backend.profileId} />
			{ways.length > 0 && (
				<span className="flex flex-wrap gap-x-3">
					{ways.map((ask) => (
						<LeaveButton key={ask} ask={ask} onClick={() => onLeave(ask)} />
					))}
				</span>
			)}
		</div>
	);
}

/** A Host with no backend this app can use: one quiet line with Set up…, or
 * why there is none to set up and Edit host, which changes that; a Set up under way or refused says so below
 * it. */
/** The key of a Host row's state word; none where its line says it all:
 * while it is set up and once it is (the button, the stage and the result say
 * so), and when the catalog can't be read (no one can tell whether it has a backend). */
function hostStatus(
	setup: HostSetup,
	run: BackendActionRun | undefined,
): string | null {
	if (run?.phase === "running" || run?.phase === "done") return null;
	switch (setup.kind) {
		case "checking":
			return "settings.backends.status.checking";
		case "offer":
			return `settings.backends.status.${setup.note?.reason ?? "none"}`;
		case "blocked":
			if (setup.reason === "unreadable") return null;
			return `settings.backends.status.${setup.profileId ? "gone" : "none"}`;
	}
}

function HostRow({
	host,
	setup,
	backend,
	onSetUp,
	onEdit,
	onLeave,
	onForget,
	onContinue,
	onLookAgain,
}: {
	host: SshHostConfig;
	setup: HostSetup;
	/** The backend this Host had, which is gone from its server. */
	backend: BackendStatus | undefined;
	onSetUp: (profileId: string) => void;
	onEdit: () => void;
	/** Settings gives way to the Host's terminal. */
	onLeave: () => void;
	onForget: (backend: BackendStatus) => void;
	/** Goes on with the removal of its backend that stopped. */
	onContinue: (backend: BackendStatus) => void;
	/** Reads the server of that removal once more. */
	onLookAgain: (profileId: string) => Promise<void>;
}) {
	const removed = useBackendRemovalStore((state) =>
		Object.values(state.runs).find(
			(candidate) =>
				candidate.phase === "done" && candidate.hostId === host.id,
		),
	);
	// Its command is gone from the server, and more of it isn't yet.
	const halfway = useBackendRemovalStore((state) =>
		backend ? shownBackendRemoval(backend, state.runs[backend.profileId]) : undefined,
	);
	const stopped = halfway?.phase === "stopped" ? halfway : undefined;
	const removal = stopped ?? (halfway?.phase === "running" ? halfway : removed);
	const run = shownBackendAction(
		undefined,
		useBackendActionStore((state) => state.runs[hostRunKey(host.id)]),
	);
	const stopsAtLogout = useBackendActionStore(
		(state) => state.stopsAtLogout[host.id] === true,
	);
	const note:
		| HostSetupNote
		| Extract<HostSetup, { kind: "blocked" }>
		| undefined =
		setup.kind === "blocked"
			? setup
			: setup.kind === "offer"
				? setup.note
				: undefined;
	const acting = setup.kind === "offer" ? actionLine(run, host.user) : null;
	const step =
		acting ??
		(note
			? {
					text: t(
						`settings.backends.host.${note.reason}`,
						"twin" in note ? { twin: note.twin } : undefined,
					),
					host: "twin" in note ? note.twin : undefined,
				}
			: null) ??
		(setup.kind === "offer" && stopsAtLogout
			? {
					text: t("settings.backends.host.stopsAtLogout", {
						command: LINGERING_FIX_COMMAND,
						user: host.user,
					}),
					code: LINGERING_FIX_COMMAND,
				}
			: null);
	const status = hostStatus(setup, run);
	return (
		<div
			data-backend-host-row={host.id}
			tabIndex={-1}
			data-setup={setup.kind}
			data-action-phase={run?.phase}
			className="@container flex flex-col gap-2"
		>
			<SettingRow title={host.name} wrapsNarrow>
				{halfway?.phase === "running" ? null : stopped && backend && !acting ? (
					<StoppedButton
						run={stopped}
						onContinue={() => onContinue(backend)}
						onLookAgain={() => onLookAgain(backend.profileId)}
					/>
				) : (
					<RowControls
						status={status && t(status)}
						warns={false}
						action={setup.kind === "offer" ? offeredBackendAction(undefined, run) : null}
						running={run?.phase === "running"}
						onAct={() => {
							if (setup.kind === "offer") onSetUp(setup.profileId);
						}}
						instead={
							setup.kind === "blocked" && setup.reason !== "unreadable" ? (
								<Button size="sm" variant="outline" onClick={onEdit}>
									<Pencil className="size-3" />
									{t("ssh.hosts.edit")}
								</Button>
							) : undefined
						}
					/>
				)}
			</SettingRow>
			{backend && <RemovalNotBegun profileId={backend.profileId} />}
			{backend && <SchedulesStillPaused profileId={backend.profileId} />}
			{removal && removal.phase !== "kept" && !acting ? (
				<RemovalLines run={removal} />
			) : (
				step && <StepLine step={step} />
			)}
			{acting && <FailedRunDetails run={run} host={{ id: host.id, onEdit, onLeave }} />}
			{backend && <NotForgotten profileId={backend.profileId} />}
			{backend?.kind === "gone" && run?.phase !== "running" && !stopped && halfway?.phase !== "running" && (
				<LeaveButton ask="forget" onClick={() => onForget(backend)} />
			)}
		</div>
	);
}
