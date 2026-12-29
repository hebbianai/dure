import type { ReactNode } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import {
	type RowLine,
	RunDetails,
	StepLine,
} from "@/components/settings/BackendRowLine";
import { Button } from "@/components/ui/button";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import { listOf, t } from "@/lib/i18n";
import type { RemovalLoss } from "@/lib/ipc/dureBackendRemoval";
import type { BackendActionRun } from "@/lib/platform/backendActions";
import {
	type BackendRemovalRun,
	dismissKeptBackendNote,
	mayFinishByItself,
	useBackendRemovalStore,
} from "@/lib/platform/backendRemoval";

/** On the server, what shows an older backend in the way, and what to do. */
const PREVIOUS_COMMAND = "dure backend previous";

/** On the server, what ends the account's programs when it logs out again. */
const LINGERING_OFF = "loginctl disable-linger";

type ShownRun = Exclude<BackendRemovalRun, { phase: "kept" }>;

/** Where the removal of a backend stands, in the row's words. */
function removalLine(run: ShownRun): RowLine {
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
				folder: path,
				tone: "done",
			};
		}
		case "stopped":
			return {
				text: t(`settings.backends.remove.stopped.${stoppedAt(run)}`),
				// Not a failure while the server may still finish by itself.
				tone: mayFinishByItself(run) ? "progress" : "failed",
			};
	}
}

/** What is known of a backend whose removal stopped. */
function stoppedAt(run: Extract<BackendRemovalRun, { phase: "stopped" }>) {
	if (run.stage === null) return "unknown";
	if (run.stage !== "files") return "running";
	return mayFinishByItself(run) ? "goesOn" : "files";
}

/** One sentence for each thing that stays, as the person may be about to hand
 * the server on. */
function stayingLines({
	untoldPhones,
	maybeUntoldPhones,
	stays,
	profilesLeft,
}: Extract<BackendRemovalRun, { phase: "done" }>): readonly {
	readonly what: string;
	readonly text: string;
	/** One to run on the server. */
	readonly command?: string;
}[] {
	const say = (what: string, name: string, all: readonly string[]) =>
		all.length === 0
			? []
			: [
					{
						what,
						text: t(`settings.backends.remove.done.${what}`, {
							[name]: listOf(all),
						}),
					},
				];
	return [
		...say("phones", "phones", untoldPhones),
		...say("phonesMaybe", "phones", maybeUntoldPhones),
		...say("releases", "releases", stays.inUse),
		...say("untold", "releases", stays.untold),
		...say("changed", "releases", stays.changed),
		...say("misplaced", "folders", stays.misplaced),
		...say("settingsCopies", "files", stays.settingsCopies),
		...(stays.lingering
			? [
					{
						what: "lingering",
						text: t("settings.backends.remove.done.lingering"),
						command: LINGERING_OFF,
					},
				]
			: []),
		...say("profiles", "profiles", profilesLeft),
	];
}

/** What a backend that a removal left running has lost, each with the command
 * that brings it back and where to run it. */
function LostParts({
	heading,
	lost,
	children,
}: {
	heading: string;
	lost: readonly RemovalLoss[];
	children?: ReactNode;
}) {
	return (
		<span
			className="flex flex-col gap-1.5 text-xs text-muted-foreground"
			data-removal-lost
		>
			{heading}
			{lost.map(({ what, command }) => (
				<span key={what} className="flex flex-col items-start gap-1.5">
					{t(`settings.backends.remove.lost.${what}`)}
					{command && (
						<CopyableCommand command={command} wrap className="self-stretch" />
					)}
				</span>
			))}
			{children}
		</span>
	);
}

/** Where a removal stands, with what the person does about it: the phones to
 * tell and what stays, or how to keep a backend that it left running. */
export function RemovalLines({ run }: { run: ShownRun }) {
	return (
		<>
			<StepLine step={removalLine(run)} />
			{run.phase === "done" &&
				stayingLines(run).map(({ what, text, command }) => (
					<span
						key={what}
						className="flex flex-col gap-1.5 text-xs text-muted-foreground wrap-anywhere"
						data-stays={what}
					>
						{text}
						{command && <CopyableCommand command={command} wrap />}
					</span>
				))}
			{run.phase === "stopped" && run.lost.length > 0 && (
				<LostParts
					heading={t("settings.backends.remove.keepInstead")}
					lost={run.lost}
				/>
			)}
			{run.phase === "stopped" && <RunDetails detail={run.detail} />}
		</>
	);
}

/** What a backend that goes on still lacks after a removal that stopped, until
 * the person puts it away. */
export function KeptBackendNote({
	profileId,
	lost,
}: {
	profileId: string;
	lost: readonly RemovalLoss[];
}) {
	return (
		<LostParts heading={t("settings.backends.remove.kept")} lost={lost}>
			<button
				type="button"
				className="self-start underline underline-offset-4 hover:text-foreground"
				onClick={() => dismissKeptBackendNote(profileId)}
			>
				{t("settings.backends.remove.kept.hide")}
			</button>
		</LostParts>
	);
}

/** Why the latest try removed nothing, until the next one. */
export function RemovalNotBegun({ profileId }: { profileId: string }) {
	const note = useBackendRemovalStore((state) => state.notBegun[profileId]);
	if (note === undefined) return null;
	return (
		<>
			<StepLine
				step={{
					text: t(`settings.backends.remove.notBegun.${note.why}`),
					command: note.why === "older" ? PREVIOUS_COMMAND : undefined,
					tone: note.why === "busy" ? "waiting" : "failed",
				}}
			/>
			<RunDetails detail={note.detail} />
		</>
	);
}

/** Setup leaves earlier schedules off. Basic hides Automations, so give
 * the command to resume one, or list them with their resume commands. */
export function SetupPausedSchedules({ run, profileId }: {
	run?: BackendActionRun;
	profileId?: string;
}) {
	const mode = useInterfaceMode();
	const paused = run?.phase === "done" ? run.removalPausedSchedules : undefined;
	if (!paused?.count || (profileId && paused.profileId !== profileId)) return null;
	const { count, scheduleId, revision } = paused;
	const number = count === 1 ? "one" : "many";
	const command = mode === "pro" ? undefined
		: scheduleId && revision
			? `dure schedule set ${scheduleId} --expected-revision ${revision} --enabled --backend ${paused.profileId}`
			: `dure schedule list --backend ${paused.profileId}`;
	return (
		<StepLine step={{
			text: t(`settings.backends.setup.paused.${mode}.${number}`, { count }),
			command,
			tone: "done",
		}} />
	);
}

/** Schedules that a removal the person gave up paused, and that couldn't be
 * turned on again. */
export function SchedulesStillPaused({ profileId }: { profileId: string }) {
	const why = useBackendRemovalStore((state) => state.stillPaused[profileId]);
	if (why === undefined) return null;
	return (
		<>
			<StepLine
				step={{
					text: t("settings.backends.remove.paused.still"),
					tone: "failed",
				}}
			/>
			<RunDetails detail={why} />
		</>
	);
}

/** Why this computer couldn't forget a backend, when the last try failed. */
export function NotForgotten({ profileId }: { profileId: string }) {
	const why = useBackendRemovalStore((state) => state.notForgotten[profileId]);
	if (why === undefined) return null;
	return (
		<>
			<StepLine
				step={{ text: t("settings.backends.forget.failed"), tone: "failed" }}
			/>
			<RunDetails detail={why} />
		</>
	);
}

/** A row's quietest control, at its foot: taking the backend away, or this
 * computer's memory of it. */
export function LeaveButton({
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
