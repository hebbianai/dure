import { Pin, RefreshCw, Server } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { KeepWhole } from "@/components/common/KeepWhole";
import { BackendLaunchFeatures } from "@/components/settings/BackendLaunchFeatures";
import {
	BackendMessages,
	useClientLinkConsents,
} from "@/components/settings/BackendMessages";
import { BackendRelays } from "@/components/settings/BackendRelays";
import {
	BackendForgetDialog,
	BackendRemoveDialog,
} from "@/components/settings/BackendRemoveDialog";
import { BackendSetupDialog } from "@/components/settings/BackendSetupDialog";
import { PageTitle } from "@/components/settings/PageTitle";
import {
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import {
	useAgentNameBySession,
	useBackendsPageState,
} from "@/components/settings/useBackendsPageState";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { currentLang, listOf, t } from "@/lib/i18n";
import type { FailedJumpHost } from "@/lib/ipc/dureBackendJumpHost";
import {
	type BackendAction,
	type BackendActionFailure,
	type BackendActionRun,
	backendActionFailureIsFact,
	backendActionWaits,
	hostRunKey,
	offeredBackendAction,
	shownBackendAction,
	shownBackendStatusKind,
	startBackendAction,
	startBackendPinAgain,
	useBackendActionStore,
	useBackendHostRequestStore,
} from "@/lib/platform/backendActions";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import type {
	BackendHostRow,
	HostSetup,
	HostSetupNote,
} from "@/lib/platform/backendHostRows";
import type { BackendFailedCheck } from "@/lib/platform/backendReleaseWatch";
import {
	type BackendRemoval,
	type BackendRemovalRun,
	backendRemoval,
	forgetRefusedRemoval,
	useBackendRemovalStore,
} from "@/lib/platform/backendRemoval";
import {
	type BackendStatus,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import {
	type PublicDocsSection,
	publicDocsSectionUrl,
} from "@/lib/platform/publicDocs";
import { messagesOnThroughOther } from "@/lib/settings/backendRelays";
import { momentLabel } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";
import type { SshHostConfig } from "@/types";
import { LINGERING_FIX_COMMAND } from "../../../cli/lib/host-lingering.mjs";

/** Settings → Backends: every SSH backend this app reaches and how it stands
 * against this app (#1751), named after the SSH Host it is the backend of,
 * then every Host without one (#1949). The title bar warns about a replaced
 * or an outdated one; this page also says which have an update, can't be
 * reached, or pin no host key (#2232). It sets one up on a Host, updates one
 * on an older release to this app's, pins one another generation replaced
 * again (#1932), and pins one that pins no host key again, once the person
 * accepts its Host's key on the card (#2232); one another computer updated
 * was pinned again by itself and says so, or says which check kept it from
 * that (#1995). Each says
 * whether its agents may message this computer's agents, and turns that on
 * or off, and which other backend's agents they may message through this
 * computer (#1799). Each also has its own launch features, such as Code
 * Mode (#2263). A row also offers to remove its backend, and to forget it here
 * when it can't be reached or is gone (#2245). */
export function BackendsPage({
	onClose,
	shown,
	removal = backendRemoval,
}: {
	onClose: () => void;
	/** The backend profile whose row the person was sent to, if any. */
	shown?: string;
	removal?: BackendRemoval;
}) {
	const { rows, backends, settled, appVersion } = useBackendsPageState();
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
	const { read, reload } = useClientLinkConsents();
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
		forgetRefusedRemoval(backend.profileId);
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
		} else if (row?.kind === "backend") {
			setLeaving({
				ask: "remove",
				backend: row.backend,
				name: row.host?.name ?? row.backend.profileId,
				hostId: row.host?.id,
			});
		}
		useBackendHostRequestStore.setState({ request: null });
	}, [asked, rows, settled]);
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
	/** The name of the other Host whose row has this backend's messages on. */
	const messagesOnFor = ({ profileId }: BackendStatus) => {
		const other =
			read.kind === "read"
				? messagesOnThroughOther(profileId, read.consents, backends)
				: undefined;
		const row = rows.find(
			(candidate) =>
				candidate.kind === "backend" && candidate.backend.profileId === other,
		);
		return row?.host?.name ?? other;
	};
	return (
		<>
			<PageTitle
				title={t("settings.backends.title")}
				desc={t("settings.backends.description")}
			/>
			<SettingsSection first>
				{rows.length === 0 ? (
					<p className="font-mono text-xs text-muted-foreground">
						{t("settings.backends.empty")}
					</p>
				) : (
					rows.map((row) =>
						row.kind === "backend" ? (
							<BackendRow
								key={row.backend.profileId}
								title={row.host?.name ?? row.backend.profileId}
								backend={row.backend}
								host={row.host}
								appVersion={appVersion}
								onKeyCard={onClose}
								onLeave={(ask) => startLeaving(ask, row.backend, row.host)}
							>
								{/* Its agents can't be reached while its profile must
								    be pinned again, and one that is gone has none:
								    nothing to let them message. */}
								{!mustPinAgain(row.backend) && row.backend.kind !== "gone" && (
									<>
										<BackendMessages
											backend={row.backend}
											read={read}
											onFor={messagesOnFor(row.backend)}
											onChanged={reload}
										/>
										<BackendRelays
											backend={row.backend}
											backends={backends}
											read={read}
											onChanged={reload}
										/>
									</>
								)}
								<BackendLaunchFeatures
									backend={row.backend}
									name={row.host?.name ?? row.backend.profileId}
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
								onForget={(backend) =>
									startLeaving("forget", backend, row.host)
								}
								backend={backends.find(
									({ profileId }) =>
										row.setup.kind === "offer" &&
										profileId === row.setup.profileId,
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
						<RemovalLines run={run} />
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

/** On the server, what shows an older backend in the way, and what to do. */
const PREVIOUS_COMMAND = "dure backend previous";

/** Where this window's removal of a backend stands, in the row's words. */
function removalLine(run: BackendRemovalRun): RowLine {
	switch (run.phase) {
		case "running":
			return {
				text: t(`settings.backends.remove.stage.${run.stage ?? "starting"}`),
				tone: "progress",
				spins: true,
			};
		case "done": {
			const path = run.keptPath ?? "~/.dure";
			return {
				text: t("settings.backends.remove.done", { path }),
				code: path,
				tone: "done",
			};
		}
		case "refused":
			return {
				text: t(`settings.backends.remove.notBegun.${run.why}`),
				command: run.why === "older" ? PREVIOUS_COMMAND : undefined,
				tone: run.why === "busy" ? "waiting" : "failed",
			};
		case "stopped":
			return {
				text: t(
					`settings.backends.remove.stopped.${run.stage === null ? "unknown" : run.stage === "files" ? "files" : "running"}`,
				),
				tone: "failed",
			};
	}
}

/** The same with what the person does about it: the phones to tell and the
 * releases that stay, or how to keep a backend that a removal left running. */
function RemovalLines({ run }: { run: BackendRemovalRun }) {
	return (
		<>
			<StepLine step={removalLine(run)} />
			{run.phase === "done" && run.untoldPhones.length > 0 && (
				<span className="text-xs text-muted-foreground" data-untold-phones>
					{t("settings.backends.remove.done.phones", {
						phones: listOf(run.untoldPhones),
					})}
				</span>
			)}
			{run.phase === "done" && run.keptReleases.length > 0 && (
				<span className="text-xs text-muted-foreground">
					{t("settings.backends.remove.done.releases", {
						releases: listOf(run.keptReleases),
					})}
				</span>
			)}
			{run.phase === "stopped" && run.lost.length > 0 && (
				<span
					className="flex flex-col gap-1.5 text-xs text-muted-foreground"
					data-removal-lost
				>
					{t("settings.backends.remove.keepInstead")}
					{run.lost.map(({ what, command }) => (
						<span key={what} className="flex flex-col items-start gap-1.5">
							{t(`settings.backends.remove.lost.${what}`)}
							{command && (
								<CopyableCommand
									command={command}
									wrap
									className="self-stretch"
								/>
							)}
						</span>
					))}
				</span>
			)}
		</>
	);
}

/** A row's quietest control, at its foot: taking the backend away, or this
 * computer's memory of it. */
function LeaveButton({
	ask,
	onClick,
}: {
	ask: "remove" | "forget";
	onClick: () => void;
}) {
	return (
		<Button
			variant="ghost"
			size="xs"
			data-leave={ask}
			className="-ml-[9px] self-start font-normal text-muted-foreground"
			onClick={onClick}
		>
			{t(
				ask === "remove"
					? "settings.backends.remove.action"
					: "settings.backends.forget.action",
			)}
		</Button>
	);
}

/** The selector of the row for the backend profile `profileId`: its own, or the
 * row of its Host where that offers to set it up again as this profile. */
function rowOf(profileId: string, rows: readonly BackendHostRow[]): string | undefined {
	for (const row of rows) {
		if (row.kind === "backend" && row.backend.profileId === profileId)
			return `[data-backend-row="${CSS.escape(profileId)}"]`;
		if (
			row.kind === "host" &&
			row.setup.kind === "offer" &&
			row.setup.profileId === profileId
		)
			return `[data-backend-host-row="${CSS.escape(row.host.id)}"]`;
	}
	return undefined;
}

/** Whether a backend can be used here only once its profile is pinned again:
 * another generation replaced it, or the profile pins no host key. */
const mustPinAgain = ({ kind }: BackendStatus) =>
	kind === "replaced" || kind === "notPinned";

/** A link to the docs section that says what to do. */
interface StepsLink {
	readonly label: string;
	readonly section: PublicDocsSection;
}

interface RowLine {
	readonly text: string;
	readonly link?: StepsLink;
	readonly tone?: "progress" | "done" | "waiting" | "failed";
	/** Work under way that no button of the row shows: the line does. */
	readonly spins?: true;
	/** A command `text` names, set whole in the code face. */
	readonly code?: string;
	/** A Host or jump host `text` names, kept on one line. */
	readonly host?: string;
	/** A command to run next, on its own line to copy, after `text`. */
	readonly command?: string;
}

/** The steps an action's link opens: how to set a backend up or add its
 * profile again for its Host, or how to update one, which also say how to
 * pin its profile to a replacing backend. */
const actionSteps = (action: BackendAction, label: string): StepsLink => ({
	label: t(label),
	section:
		action === "setup" || action === "pinAgain"
			? "add-a-remote-backend"
			: "update-a-backend",
});

/** Refusals whose fix is a command to run on the host. */
const FAILURE_COMMANDS: Partial<Record<BackendActionFailure, string>> = {
	lingering: LINGERING_FIX_COMMAND,
};

/** Refusals whose next step is another section than the action's own. */
const FAILURE_STEPS: Partial<Record<BackendActionFailure, () => StepsLink>> = {
	otherBackend: () => ({
		label: t("settings.backends.addAgainSteps"),
		section: "add-a-remote-backend",
	}),
};

/** Each action's control and the keys of what its run says. */
const ACTION_UI = {
	setup: {
		icon: Server,
		label: "settings.backends.setup.label",
		busy: "settings.backends.setup.busy",
		starting: "settings.backends.setup.starting",
		done: "settings.backends.setup.done",
		steps: "settings.backends.setupSteps",
	},
	update: {
		icon: RefreshCw,
		label: "common.update",
		busy: "common.updating",
		starting: "settings.backends.update.starting",
		done: "settings.backends.update.updated",
		steps: "settings.backends.updateSteps",
	},
	repin: {
		icon: Pin,
		label: "settings.backends.repin.label",
		busy: "settings.backends.repin.busy",
		starting: "settings.backends.repin.starting",
		done: "settings.backends.repin.done",
		steps: "settings.backends.repinSteps",
	},
	pinAgain: {
		icon: Pin,
		label: "settings.backends.pinAgain.label",
		busy: "settings.backends.pinAgain.busy",
		starting: "settings.backends.pinAgain.starting",
		done: "settings.backends.pinAgain.done",
		steps: "settings.backends.repinSteps",
	},
} as const satisfies Record<BackendAction, unknown>;

/** Where this window's action for the backend stands, once one started.
 * `user` is the account the backend runs as on its host. */
function actionLine(
	run: BackendActionRun | undefined,
	user: string,
): RowLine | null {
	if (!run) return null;
	const ui = ACTION_UI[run.action];
	switch (run.phase) {
		case "running":
			return {
				text: run.progress
					? t(`settings.backends.${run.action}.stage.${run.progress.stage}`, {
							name: run.progress.name ?? "",
						})
					: t(ui.starting),
				tone: "progress",
			};
		case "done":
			return {
				text: t(ui.done, { version: run.version ?? "" }),
				tone: "done",
			};
		case "failed":
			return {
				text: t(`settings.backends.${run.action}.failed.${run.failure}`, { user }),
				link: FAILURE_STEPS[run.failure]?.() ?? actionSteps(run.action, ui.steps),
				command: FAILURE_COMMANDS[run.failure],
				// What the host is, said plainly: nothing failed that a retry fixes.
				tone: backendActionFailureIsFact(run.failure)
					? undefined
					: backendActionWaits(run.failure)
						? "waiting"
						: "failed",
			};
	}
}

/** Why a replaced backend wasn't pinned again by itself, when a check
 * failed, naming both releases where an older one came with them. */
function replacedLine(failed: BackendFailedCheck | undefined): string {
	if (!failed) return t("settings.backends.next.replaced");
	if (failed.check === "olderRelease" && failed.releases)
		return t(
			"settings.backends.next.replacedCheck.olderReleaseNamed",
			failed.releases,
		);
	return t(`settings.backends.next.replacedCheck.${failed.check}`);
}

/** Which jump host stopped the way to a backend, and why. */
function jumpHostLine(jumpHost: FailedJumpHost): RowLine {
	const key = `settings.backends.next.jumpHost.${jumpHost.failure}`;
	if (jumpHost.failure === "unclear") return { text: t(key) };
	const { name } = jumpHost;
	return { text: t(key, { jumpHost: name }), host: name };
}

/** What to do about a backend. */
function nextStep(
	backend: BackendStatus,
	appVersion: string | undefined,
): RowLine | null {
	const update = actionSteps("update", "settings.backends.updateSteps");
	switch (backend.kind) {
		case "outdated":
			return {
				text:
					backend.reason === "fix"
						? t("settings.backends.next.fix", {
								minimum: MINIMUM_BACKEND_RELEASE,
							})
						: t("settings.backends.next.features"),
				link: update,
			};
		case "behind":
			return {
				text: t("settings.backends.next.behind", { app: appVersion ?? "" }),
				link: update,
			};
		case "replaced":
			return { text: replacedLine(backend.failedCheck) };
		case "notPinned":
			return {
				text: t("settings.backends.next.notPinned"),
				link: actionSteps("pinAgain", "settings.backends.repinSteps"),
			};
		// Its profile serves no Host here, so there is none to set it up on.
		case "gone":
			return {
				text: t("settings.backends.host.gone"),
				link: actionSteps("setup", "settings.backends.setupSteps"),
			};
		case "unreachable":
			// The way out is at the jump host, not in the pin.
			if (backend.jumpHost) return jumpHostLine(backend.jumpHost);
			return {
				text: t("settings.backends.next.unreachable"),
				link: actionSteps("repin", "settings.backends.repinSteps"),
			};
		default:
			return null;
	}
}

/** A row's line, under its title, status and button at the row's full width:
 * what it says, the docs it links to, and
 * the command it says to run. */
function StepLine({ step }: { step: RowLine }) {
	const { link, command } = step;
	const docs = link && (
		<button
			type="button"
			className="text-xs text-muted-foreground underline underline-offset-4 hover:text-foreground"
			onClick={() =>
				void openExternalUrl(publicDocsSectionUrl(currentLang(), link.section))
			}
		>
			{link.label}
		</button>
	);
	const line = (
		<span
			aria-live={step.tone ? "polite" : undefined}
			className={cn(
				"text-xs text-muted-foreground",
				step.tone === "done" && "text-foreground",
				step.tone === "failed" && "text-destructive",
				step.spins && "flex items-center gap-2",
			)}
		>
			{step.spins && <DureLoader decorative />}
			<KeepWhole
				text={step.text}
				name={step.code ?? step.host}
				className={
					step.code && "rounded-sm bg-surface-sunken px-1 font-mono text-[0.88em]"
				}
			/>
			{docs && !command && <> {docs}</>}
		</span>
	);
	if (!command) return line;
	// The sentence leads into the command, so the docs follow it.
	return (
		<span className="flex flex-col items-start gap-1.5">
			{line}
			<CopyableCommand command={command} wrap className="self-stretch" />
			{docs}
		</span>
	);
}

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

/** What a refused run's CLI said, under Details. */
function RunDetails({ detail }: { detail: string | undefined }) {
	if (!detail) return null;
	return (
		<details className="text-xs text-muted-foreground">
			<summary className="cursor-pointer">{t("common.details")}</summary>
			<pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words font-mono text-meta">
				{detail}
			</pre>
		</details>
	);
}

function BackendRow({
	title,
	backend,
	host,
	appVersion,
	onKeyCard,
	onLeave,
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
	/** Asks before removing the backend, or forgetting it here. */
	onLeave: (ask: "remove" | "forget") => void;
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
	const latest = useBackendRemovalStore((state) => state.runs[backend.profileId]);
	// A removal that changed nothing leaves the row as it was.
	const removal = latest?.phase === "refused" ? undefined : latest;
	const step = latest
		? null
		: (actionLine(run, remote?.user ?? "") ?? nextStep(backend, appVersion));
	const unreachable = kind === "unreachable" && !removal;
	/** What its foot offers. One that can't be reached can be forgotten here, and
	 * a server that answers while its backend doesn't can still be cleaned up.
	 * Without a pinned key nobody can look at the server. */
	const ways: readonly ("remove" | "forget")[] =
		removal || kind === "checking" || run?.phase === "running"
			? []
			: kind === "gone" || kind === "notPinned"
				? ["forget"]
				: unreachable
					? ["remove", "forget"]
					: ["remove"];
	// The row that warns is the call to action: the backend lacks what this
	// app needs, or can't be used here until it is pinned again.
	const warns =
		kind === "outdated" || kind === "replaced" || kind === "notPinned";
	// Pin again… asks about the key of the Host the profile is linked to, so
	// only that Host's row offers it.
	const linkedHost =
		backend.kind === "notPinned" && host?.id === backend.hostId
			? host
			: undefined;
	const offered = offeredBackendAction(backend, run);
	const action = offered === "pinAgain" && !linkedHost ? null : offered;
	return (
		<div
			data-backend-row={backend.profileId}
			tabIndex={-1}
			data-status={kind}
			data-action={run?.action}
			data-action-phase={run?.phase}
			className="flex flex-col gap-2"
		>
			<SettingRow
				title={title}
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
					// While it is removed, and once that stopped, its line says it.
					status={removal ? null : t(`settings.backends.status.${kind}`)}
					warns={warns}
					action={removal ? null : action}
					instead={
						removal?.phase === "stopped" ? (
							<Button
								size="sm"
								variant="outline"
								onClick={() => onLeave("remove")}
							>
								{t("settings.backends.remove.goOn")}
							</Button>
						) : unreachable ? (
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
			{latest && <RemovalLines run={latest} />}
			{step && <StepLine step={step} />}
			<RunDetails
				detail={
					latest && "detail" in latest
						? latest.detail
						: run?.phase === "failed"
							? run.detail
							: undefined
				}
			/>
			{!removal && children}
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
 * why there is none to set up; a Set up under way or refused says so below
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
			return setup.reason === "unreadable"
				? null
				: "settings.backends.status.none";
	}
}

function HostRow({
	host,
	setup,
	backend,
	onSetUp,
	onForget,
}: {
	host: SshHostConfig;
	setup: HostSetup;
	/** The backend this Host had, which is gone from its server. */
	backend: BackendStatus | undefined;
	onSetUp: (profileId: string) => void;
	onForget: (backend: BackendStatus) => void;
}) {
	const removed = useBackendRemovalStore((state) =>
		Object.values(state.runs).find(
			(candidate) =>
				candidate.phase === "done" && candidate.hostId === host.id,
		),
	);
	const run = shownBackendAction(
		undefined,
		useBackendActionStore((state) => state.runs[hostRunKey(host.id)]),
	);
	const stopsAtLogout = useBackendActionStore(
		(state) => state.stopsAtLogout[host.id] === true,
	);
	const note: HostSetupNote | Extract<HostSetup, { kind: "blocked" }> | undefined =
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
			className="flex flex-col gap-2"
		>
			<SettingRow title={host.name}>
				<RowControls
					status={status && t(status)}
					warns={false}
					action={setup.kind === "offer" ? offeredBackendAction(undefined, run) : null}
					running={run?.phase === "running"}
					onAct={() => {
						if (setup.kind === "offer") onSetUp(setup.profileId);
					}}
				/>
			</SettingRow>
			{removed && !acting ? (
				<RemovalLines run={removed} />
			) : (
				step && <StepLine step={step} />
			)}
			<RunDetails detail={run?.phase === "failed" ? run.detail : undefined} />
			{backend?.kind === "gone" && run?.phase !== "running" && (
				<LeaveButton ask="forget" onClick={() => onForget(backend)} />
			)}
		</div>
	);
}
