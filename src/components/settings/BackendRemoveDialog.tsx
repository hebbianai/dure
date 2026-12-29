import {
	type ReactNode,
	useCallback,
	useEffect,
	useRef,
	useState,
} from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { KeepWhole } from "@/components/common/KeepWhole";
import { Button, ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { listOf, t } from "@/lib/i18n";
import type {
	BackendRemovalPlan,
	BackendRemovalPlanRead,
	RemovalAgent,
} from "@/lib/ipc/dureBackendRemoval";
import {
	type BackendRemoval,
	backendRemovalRefusal,
	folderInHome,
	removalFreesBytes,
	updateGetsPast,
} from "@/lib/platform/backendRemoval";
import { formatSize } from "@/lib/usage/systemResources";
import type { Provider } from "@/types";

/** A folder named inside a sentence: whole, and broken where it must be. */
const FOLDER =
	"rounded-sm bg-surface-sunken px-1 font-mono text-[0.88em] whitespace-normal wrap-anywhere";

/** A server named inside a sentence: whole on one line where one holds it. */
const SERVER = "inline-block max-w-full whitespace-normal wrap-anywhere";
/** On the server, what shows a backend that a removal told to stop and that
 * hung, with the way to end it. */
const PREVIOUS_COMMAND = "dure backend previous";
/** The two that the sentence about skills names. */
const SKILL_COMMANDS = ["dure skills install", "dure skills remove"];

/** Asks before removing the Dure backend `profileId` from the server called
 * `name`: what the person loses and keeps, and what stays there for them to
 * delete, or why it can't be removed now, such as agents that run there. It
 * stops agents only on request and removes nothing until confirmation. */
export function BackendRemoveDialog({
	name,
	profileId,
	hostId,
	version,
	removal,
	agentName,
	onUpdate,
	onForget,
	onClose,
}: {
	/** The Host the backend is on, or its profile when it serves none. */
	name: string;
	profileId: string;
	/** The registered Host it serves, if any. */
	hostId: string | undefined;
	/** The release it runs, when known. */
	version: string | null;
	removal: BackendRemoval;
	/** An agent's name in this app, by its session, when this app knows it. */
	agentName: (sessionId: string) => string | undefined;
	onUpdate: () => void;
	onForget: () => void;
	onClose: () => void;
}) {
	const [read, setRead] = useState<BackendRemovalPlanRead | null>(null);
	const { readPlan, resumeSchedules } = removal;
	const [stage, setStage] = useState<"schedules" | "agents" | null>(null);
	// A second attempt only reports newly paused schedules.
	const [paused, setPaused] = useState<readonly string[]>([]);
	// Only the latest reading speaks, and none once the dialog has closed.
	const latest = useRef(0);
	// What this dialog paused is turned on again unless the removal goes on,
	// also when the pause is still under way as the dialog closes.
	const undo = useRef(new Set<string>());
	const preparing = useRef<Promise<unknown>>(Promise.resolve());
	const confirmed = useRef(false);
	const look = useCallback(
		(
			agents?: readonly RemovalAgent[],
			schedules: readonly string[] = [],
		) => {
			const mine = ++latest.current;
			const toUndo = undo.current;
			setStage(agents ? "schedules" : null);
			if (!agents) setRead(null);
			const next = agents
				? readPlan(profileId, {
						sessionIds: agents.map((agent) => agent.sessionId),
						onStage: (step) => {
							if (latest.current === mine) setStage(step);
						},
					})
				: readPlan(profileId);
			preparing.current = next.then((answer) => {
				// Without a plan nobody can say which of them were paused.
				const pausedNow =
					answer.kind === "plan" ? answer.plan.pausedSchedules : schedules;
				for (const id of pausedNow ?? []) toUndo.add(id);
				if (latest.current !== mine) return;
				latest.current += 1;
				setStage(null);
				if (answer.kind === "plan") {
					const { pausedSchedules, stops } = answer.plan;
					setPaused((before) =>
						[...new Set([...before, ...(pausedSchedules ?? [])])].filter(
							(id) => !stops.schedules?.includes(id),
						),
					);
				}
				setRead(answer);
			});
		},
		[readPlan, profileId],
	);
	useEffect(() => {
		const toUndo = new Set<string>();
		undo.current = toUndo;
		confirmed.current = false;
		setPaused([]);
		look();
		return () => {
			latest.current += 1;
			if (confirmed.current) return;
			void preparing.current.then(() => {
				if (toUndo.size > 0) void resumeSchedules(profileId, [...toUndo]);
			});
		};
	}, [look, profileId, resumeSchedules]);

	const refusal =
		read?.kind === "plan" ? backendRemovalRefusal(read.plan) : null;
	if (read?.kind === "unreachable")
		return (
			<RemoveFrame
				state="unreachable"
				title={t("settings.backends.remove.unreachable.title", { host: name })}
				name={name}
				onClose={onClose}
			>
				<DialogDescription>
					<KeepWhole
						text={t("settings.backends.remove.unreachable.text", {
							host: name,
						})}
						name={name}
						className={SERVER}
					/>
				</DialogDescription>
				<Details text={read.message} />
				<DialogFooter className="sm:justify-between">
					<Button
						variant="ghost"
						className="self-center font-normal text-muted-foreground sm:-ml-3"
						onClick={onForget}
					>
						{t("settings.backends.forget.action")}
					</Button>
					<span className="flex gap-2 max-sm:flex-col-reverse">
						<ConfirmationButton variant="glass" onClick={onClose}>
							{t("common.cancel")}
						</ConfirmationButton>
						<ConfirmationButton onClick={() => look()}>
							{t("settings.backends.remove.tryAgain")}
						</ConfirmationButton>
					</span>
				</DialogFooter>
			</RemoveFrame>
		);
	if (read?.kind === "forgotten")
		return (
			<RemoveFrame
				state="refused"
				title={t("settings.backends.remove.refused.title", { host: name })}
				name={name}
				onClose={onClose}
			>
				<DialogDescription>
					{t("settings.backends.remove.refused.forgotten")}
				</DialogDescription>
				<DialogFooter>
					<ConfirmationButton variant="glass" onClick={onClose}>
						{t("common.close")}
					</ConfirmationButton>
				</DialogFooter>
			</RemoveFrame>
		);
	if (refusal === "gone")
		return (
			<BackendForgetDialog
				name={name}
				gone
				isHost={hostId !== undefined}
				onConfirm={() => removal.forget(profileId)}
				onClose={onClose}
			/>
		);
	if (read !== null && (read.kind === "unread" || refusal !== null)) {
		const why = refusal ?? "unknown";
		const updates = updateGetsPast(why);
		const plan = read.kind === "plan" ? read.plan : undefined;
		const agents = why === "agents" ? plan?.stops.agents : null;
		const canStop = agents && plan?.canStopAgents;
		const schedules = plan?.stops.schedules?.length ?? 0;
		const stopped = plan?.stoppedAgents?.length ?? 0;
		const total = plan?.stopTotal ?? 0;
		const blocked = agents?.filter((agent) => agent.cannotStop) ?? [];
		const names =
			blocked.length === agents?.length
				? []
				: blocked.map(
						(agent) =>
							agentName(agent.sessionId) ?? agent.name ?? agent.sessionId,
					);
		const folders =
			why === "linked"
				? (plan?.linked ?? [])
				: plan?.app
					? [plan.app.dataFolder]
					: [];
		return (
			<RemoveFrame
				state="refused"
				title={t("settings.backends.remove.refused.title", { host: name })}
				name={name}
				onClose={onClose}
			>
				<DialogDescription>
					{canStop ? (
						[
							t("settings.backends.remove.agents.running"),
							schedules > 0 &&
								t(
									schedules === 1
										? "settings.backends.remove.agents.schedule"
										: "settings.backends.remove.agents.schedules",
									{ count: schedules },
								),
							agents.some((agent) => agent.overSsh) &&
								t("settings.backends.remove.agents.ssh"),
						]
							.filter(Boolean)
							.join(" ")
					) : (
						<KeepWhole
							text={t(
								`settings.backends.remove.refused.${why === "update" && !version ? "updateUnknown" : why}`,
								{
									version: version ?? "",
									team: listOf(plan?.stops.teams ?? []),
									folder: listOf(folders),
								},
							)}
							name={folders}
							className={FOLDER}
						/>
					)}
				</DialogDescription>
				{agents && (
					<>
						{!stage && stopped > 0 && stopped < total && (
							<p className="text-sm">
								{t("settings.backends.remove.agents.partial", {
									stopped,
									total,
								})}
							</p>
						)}
						<RunningAgents
							agents={agents}
							kept={plan?.keeps.data?.path}
							agentName={agentName}
						/>
						{!canStop && (
							<CopyableCommand
								command={`dure stop AGENT --keep --backend ${profileId}`}
								wrap
							/>
						)}
						{!stage && blocked.length > 0 && (
							<p className="text-sm wrap-anywhere">
								<KeepWhole
									text={t(
										names.length > 0
											? "settings.backends.remove.agents.leftNamed"
											: "settings.backends.remove.agents.left",
										{ agents: listOf(names), host: name },
									)}
									name={[...names, name]}
									className={SERVER}
								/>
							</p>
						)}
						{stage && (
							<p className="flex items-center gap-2 text-sm" role="status">
								<DureLoader decorative />
								{t(
									stage === "schedules"
										? "settings.backends.remove.agents.pausing"
										: "settings.backends.remove.agents.stopping",
								)}
							</p>
						)}
					</>
				)}
				{!stage && plan?.stopError && (
					<p className="text-sm wrap-anywhere" role="alert">
						{plan.stopError}
					</p>
				)}
				{why === "hung" && <CopyableCommand command={PREVIOUS_COMMAND} wrap />}
				<Details
					text={
						read.kind === "plan"
							? (read.plan.refusal?.message ?? "")
							: read.message
					}
				/>
				{canStop ? (
					<DialogActionFooter
						onCancel={onClose}
						confirmLabel={t(
							// None of them stopped when asked: don't promise it again.
							blocked.length === agents.length
								? "settings.backends.remove.tryAgain"
								: agents.length === 1
									? "settings.backends.remove.agents.stopOne"
									: "settings.backends.remove.agents.stopMany",
							{ count: agents.length },
						)}
						disabled={stage !== null}
						wholeLabel
						onConfirm={() => look(agents, plan?.stops.schedules ?? [])}
					/>
				) : updates ||
					why === "unknown" ||
					why === "agents" ||
					why === "linked" ? (
					<DialogActionFooter
						onCancel={onClose}
						confirmLabel={t(
							updates ? "common.update" : "settings.backends.remove.tryAgain",
						)}
						onConfirm={updates ? onUpdate : () => look()}
					/>
				) : (
					<DialogFooter>
						<ConfirmationButton variant="glass" onClick={onClose}>
							{t("common.close")}
						</ConfirmationButton>
					</DialogFooter>
				)}
			</RemoveFrame>
		);
	}
	return (
		<RemoveFrame
			state={read ? "plan" : "reading"}
			title={t("settings.backends.remove.title", { host: name })}
			name={name}
			onClose={onClose}
		>
			{read ? (
				<PlanAndConfirm
					name={name}
					isHost={hostId !== undefined}
					plan={read.plan}
					paused={paused.length}
					onClose={onClose}
					onConfirm={() => {
						confirmed.current = true;
						removal.remove({ profileId, hostId }, read.plan, [
							...undo.current,
						]);
						onClose();
					}}
				/>
			) : (
				<>
					<DialogDescription
						className="flex items-center gap-2"
						aria-live="polite"
					>
						<DureLoader decorative />
						{t("settings.backends.remove.looking", { host: name })}
					</DialogDescription>
					<DialogActionFooter
						onCancel={onClose}
						confirmLabel={<ServerButtonLabel which="confirm" name={name} />}
						variant="destructive"
						wholeLabel
						disabled
						onConfirm={() => {}}
					/>
				</>
			)}
		</RemoveFrame>
	);
}

/** The button that removes names its server, whole: on a line of its own when
 * it doesn't fit beside the words, and broken only when no line holds it. */
function ServerButtonLabel({
	which,
	name,
}: {
	which: "confirm" | "confirmRest";
	name: string;
}) {
	return (
		<span>
			<KeepWhole
				text={t(`settings.backends.remove.${which}`, { host: name })}
				name={name}
				className={SERVER}
			/>
		</span>
	);
}

function RemoveFrame({
	state,
	title,
	name,
	onClose,
	children,
}: {
	state: "reading" | "plan" | "refused" | "unreachable";
	title: string;
	name: string;
	onClose: () => void;
	children: ReactNode;
}) {
	return (
		<Dialog open onOpenChange={(open) => !open && onClose()}>
			<DialogContent
				// Scrolls as a whole, so the button comes after all it confirms.
				className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
				showCloseButton={false}
				data-backend-remove-dialog={state}
			>
				<DialogHeader>
					<DialogTitle>
						<KeepWhole text={title} name={name} className={SERVER} />
					</DialogTitle>
				</DialogHeader>
				{children}
			</DialogContent>
		</Dialog>
	);
}

/** Which agent a settings file there belongs to. */
const SETTINGS_OF = [
	[/\.claude/, "Claude"],
	[/\.codex/, "Codex"],
] as const;

/** What the removal deletes or changes on the server, in one sentence. */
function whatGoes({ removes }: BackendRemovalPlan): string {
	const agents = SETTINGS_OF.filter(([path]) =>
		removes.providerSettings.some((file) => path.test(file)),
	).map(([, agent]) => agent);
	return t("settings.backends.remove.removes.text", {
		parts: listOf(
			[
				removes.releases.length + removes.leftovers.length > 0 &&
					t("settings.backends.remove.removes.releases"),
				removes.commands.length > 0 &&
					t("settings.backends.remove.removes.commands"),
				removes.service && t("settings.backends.remove.removes.service"),
				agents.length > 0 &&
					t("settings.backends.remove.removes.settings", {
						agents: listOf(agents),
					}),
				removes.chatRuntime !== null &&
					t("settings.backends.remove.removes.chatRuntime"),
				t("settings.backends.remove.removes.rest"),
			].filter((part) => part !== false),
		),
	});
}

/** The plan in words, and its one confirmation. */
function PlanAndConfirm({
	name,
	isHost,
	plan,
	paused,
	onClose,
	onConfirm,
}: {
	name: string;
	/** Whether `name` is a Host registered here, which stays. */
	isHost: boolean;
	plan: BackendRemovalPlan;
	paused: number;
	onClose: () => void;
	onConfirm: () => void;
}) {
	const schedules = plan.stops.schedules?.length ?? 0;
	const phones = plan.stops.phones ?? [];
	const freed = removalFreesBytes(plan);
	const kept = plan.keeps.data?.path;
	return (
		<>
			{/* One grid, so that every label and text keeps its column. */}
			<div className="grid grid-cols-[minmax(0,1fr)] gap-x-5 gap-y-1 text-sm sm:grid-cols-[auto_minmax(0,1fr)] sm:gap-y-3">
				<DialogDescription asChild>
					<dl className="contents">
						{/* Its backend has stopped: nothing more is lost. */}
						{plan.continues && (
							<p className="text-foreground sm:col-span-2" data-continues>
								{t("settings.backends.remove.continues")}
							</p>
						)}
						{!plan.continues && (
							<Part label={t("settings.backends.remove.lose.label")}>
								<p>{t("settings.backends.remove.lose.text")}</p>
								{paused > 0 && (
									<p className="text-foreground">
										{t(
											paused === 1
												? "settings.backends.remove.paused.one"
												: "settings.backends.remove.paused.many",
											{ count: paused },
										)}
									</p>
								)}
								{(schedules > 0 || phones.length > 0) && (
									<p className="text-foreground">
										{[
											schedules > 0 &&
												t(
													schedules === 1
														? "settings.backends.remove.lose.schedule"
														: "settings.backends.remove.lose.schedules",
													{ count: schedules },
												),
											phones.length > 0 &&
												t("settings.backends.remove.lose.phones", {
													phones: listOf(phones),
												}),
										]
											.filter(Boolean)
											.join(" ")}
									</p>
								)}
							</Part>
						)}
						<Part label={t("settings.backends.remove.keep.label")}>
							<WorktreesKept worktrees={plan.keeps.worktrees} kept={kept} />
							{plan.keeps.skills && (
								<p className="text-foreground" data-skills-kept>
									<KeepWhole
										text={t("settings.backends.remove.keep.skills")}
										name={SKILL_COMMANDS}
										className={FOLDER}
									/>
								</p>
							)}
							<p>
								{t("settings.backends.remove.keep.text")}
								{/* Without a Host here, nothing of it stays in Dure. */}
								{isHost && (
									<>
										{" "}
										<KeepWhole
											text={t("settings.backends.remove.keep.host", {
												host: name,
											})}
											name={name}
											className={SERVER}
										/>
									</>
								)}
							</p>
							{(
								[
									["releases", plan.keeps.releases.inUse],
									["untold", plan.keeps.releases.untold],
									["changed", plan.keeps.releases.changed],
								] as const
							).map(
								([why, releases]) =>
									releases.length > 0 && (
										<p key={why} className="text-foreground">
											{t(`settings.backends.remove.done.${why}`, {
												releases: listOf(releases),
											})}
										</p>
									),
							)}
						</Part>
						<Part label={t("settings.backends.remove.removes.label")}>
							<p>{whatGoes(plan)}</p>
							{plan.profilesHere.length > 0 && (
								<p className="wrap-anywhere">
									{t(
										plan.profilesHere.length === 1
											? "settings.backends.remove.removes.profile"
											: "settings.backends.remove.removes.profiles",
										{ profiles: listOf(plan.profilesHere) },
									)}
								</p>
							)}
						</Part>
						{freed !== null && freed > 0 && (
							<Part label={t("settings.backends.remove.frees.label")}>
								<p>
									<KeepWhole
										text={t("settings.backends.remove.frees.text", {
											size: formatSize(freed),
											host: name,
										})}
										name={name}
										className={SERVER}
									/>
								</p>
							</Part>
						)}
					</dl>
				</DialogDescription>
				{kept && (
					<p className="my-1 sm:col-span-2" data-sign-ins-stay>
						<KeepWhole
							text={t("settings.backends.remove.stays", { path: kept })}
							name={kept}
							className={FOLDER}
						/>
					</p>
				)}
			</div>
			<DialogActionFooter
				onCancel={onClose}
				confirmLabel={
					<ServerButtonLabel
						which={plan.continues ? "confirmRest" : "confirm"}
						name={name}
					/>
				}
				variant="destructive"
				wholeLabel
				onConfirm={onConfirm}
			/>
		</>
	);
}

/** The agents running there, by this app's name for each, then the one it got
 * there, with its folder. */
function RunningAgents({
	agents,
	kept,
	agentName,
}: {
	agents: readonly RemovalAgent[];
	kept: string | undefined;
	agentName: (sessionId: string) => string | undefined;
}) {
	return (
		<ul
			aria-label={t("settings.backends.remove.agents.label")}
			data-running-agents={agents.length}
			className="flex flex-col gap-1.5"
		>
			{agents.map((agent) => {
				const provider =
					agent.provider in PROVIDERS
						? (agent.provider as Provider)
						: undefined;
				const label = provider ? PROVIDERS[provider].label : agent.provider;
				const name =
					agentName(agent.sessionId) ??
					agent.name ??
					(agent.cannotStop ? `${label} (${agent.sessionId})` : label);
				return (
					<li
						key={agent.sessionId}
						className="grid grid-cols-[13px_1fr] gap-x-2"
					>
						<span className="flex h-5 items-center">
							{provider && <ProviderGlyph provider={provider} />}
						</span>
						<span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
							<span className="min-w-0 wrap-anywhere">
								<KeepWhole text={name} name={name} className={SERVER} />
							</span>
							<span className="min-w-0 font-mono text-xs text-muted-foreground wrap-anywhere">
								{agent.cwd && folderInHome(agent.cwd, kept)}
							</span>
							{!agent.stateKnown && (
								<span className="text-xs text-muted-foreground">
									{t("settings.backends.remove.agents.maybe")}
								</span>
							)}
						</span>
					</li>
				);
			})}
		</ul>
	);
}

/** For one worktree, and for more. */
const KEPT_LABELS = {
	uncommitted: [
		"settings.backends.remove.keep.uncommitted",
		"settings.backends.remove.keep.uncommittedMany",
	],
	unread: [
		"settings.backends.remove.keep.unchecked",
		"settings.backends.remove.keep.uncheckedMany",
	],
} as const;

/** The worktrees there with uncommitted work, first among what stays: it is
 * the one thing that exists nowhere else. */
function WorktreesKept({
	worktrees,
	kept,
}: {
	worktrees: BackendRemovalPlan["keeps"]["worktrees"];
	kept: string | undefined;
}) {
	if (worktrees === null)
		return (
			<p className="text-foreground">
				{t("settings.backends.remove.keep.notLooked")}
			</p>
		);
	return (["uncommitted", "unread"] as const).map(
		(which) =>
			worktrees[which].length > 0 && (
				<div
					key={which}
					className="flex flex-col gap-1 text-foreground"
					data-worktrees-kept={which}
				>
					{t(KEPT_LABELS[which][worktrees[which].length === 1 ? 0 : 1], {
						count: worktrees[which].length,
					})}
					<Folders folders={worktrees[which]} kept={kept} />
				</div>
			),
	);
}

/** The most folders shown at once, and how many are when there are more. */
const FOLDERS_AT_ONCE = 8;
const FIRST_FOLDERS = 6;

/** Every folder, or the first ones with the number of the rest, which opens
 * them in place. */
function Folders({
	folders,
	kept,
}: {
	folders: readonly string[];
	kept: string | undefined;
}) {
	const [all, setAll] = useState(folders.length <= FOLDERS_AT_ONCE);
	return (
		<>
			<ul className="flex flex-col gap-0.5 font-mono text-xs text-muted-foreground">
				{(all ? folders : folders.slice(0, FIRST_FOLDERS)).map((folder) => (
					<li key={folder} className="wrap-anywhere">
						{folderInHome(folder, kept)}
					</li>
				))}
			</ul>
			{!all && (
				<button
					type="button"
					className="self-start text-xs text-muted-foreground underline underline-offset-4 hover:text-foreground"
					onClick={() => setAll(true)}
				>
					{t("settings.backends.remove.keep.more", {
						count: folders.length - FIRST_FOLDERS,
					})}
				</button>
			)}
		</>
	);
}

function Part({ label, children }: { label: string; children: ReactNode }) {
	return (
		<>
			<dt className="font-medium text-foreground max-sm:not-first:mt-2">
				{label}
			</dt>
			<dd className="flex flex-col gap-1.5">{children}</dd>
		</>
	);
}

/** The CLI's own sentence. */
function Details({ text }: { text: string }) {
	if (!text) return null;
	return (
		<details className="text-xs text-muted-foreground">
			<summary className="cursor-pointer">{t("common.details")}</summary>
			<pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words font-mono text-meta">
				{text}
			</pre>
		</details>
	);
}

/** Asks before this computer forgets a backend. Nothing on the server changes,
 * and whether a backend runs there isn't known: it says only what is. */
export function BackendForgetDialog({
	name,
	gone,
	isHost,
	onConfirm,
	onClose,
}: {
	name: string;
	/** Whether the server answered that no backend is there any more. */
	gone: boolean;
	/** Whether `name` is a Host registered here, which stays. */
	isHost: boolean;
	onConfirm: () => void;
	onClose: () => void;
}) {
	const say = (key: string) => (
		<KeepWhole
			text={t(`settings.backends.forget.${key}`, { host: name })}
			name={name}
			className={SERVER}
		/>
	);
	return (
		<Dialog open onOpenChange={(open) => !open && onClose()}>
			<DialogContent
				className="sm:max-w-md"
				showCloseButton={false}
				data-backend-forget-dialog={gone ? "gone" : "unknown"}
			>
				<DialogHeader>
					<DialogTitle>{say("title")}</DialogTitle>
				</DialogHeader>
				<DialogDescription asChild>
					<div className="flex flex-col gap-3">
						<p className="text-foreground">
							{say(gone ? "gone" : "nothingChanges")}
						</p>
						<p>
							{say("text")}
							{isHost && <> {say("hostStays")}</>}
						</p>
					</div>
				</DialogDescription>
				<DialogActionFooter
					onCancel={onClose}
					confirmLabel={t("settings.backends.forget.confirm")}
					onConfirm={() => {
						onConfirm();
						onClose();
					}}
				/>
			</DialogContent>
		</Dialog>
	);
}
