import { CopyableCommand } from "@/components/common/CopyableCommand";
import {
	type RowLine,
	RunDetails,
	StepLine,
} from "@/components/settings/BackendRowLine";
import { Button } from "@/components/ui/button";
import { listOf, t } from "@/lib/i18n";
import {
	type BackendRemovalRun,
	useBackendRemovalStore,
} from "@/lib/platform/backendRemoval";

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

/** One sentence for each thing that stays, as the person may be about to hand
 * the server on. */
function stayingLines({
	untoldPhones,
	stays,
	profilesLeft,
}: Extract<BackendRemovalRun, { phase: "done" }>): readonly {
	readonly what: string;
	readonly text: string;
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
		...say("releases", "releases", stays.inUse),
		...say("changed", "releases", stays.changed),
		...say("misplaced", "folders", stays.misplaced),
		...say("profiles", "profiles", profilesLeft),
	];
}

/** The same with what the person does about it: the phones to tell and what
 * stays, or how to keep a backend that a removal left running. */
export function RemovalLines({ run }: { run: BackendRemovalRun }) {
	return (
		<>
			<StepLine step={removalLine(run)} />
			{run.phase === "done" &&
				stayingLines(run).map(({ what, text }) => (
					<span
						key={what}
						className="text-xs text-muted-foreground wrap-anywhere"
						data-stays={what}
					>
						{text}
					</span>
				))}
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
