import { CopyableCommand } from "@/components/common/CopyableCommand";
import { type RowLine, StepLine } from "@/components/settings/BackendRowLine";
import { Button } from "@/components/ui/button";
import { listOf, t } from "@/lib/i18n";
import type { BackendRemovalRun } from "@/lib/platform/backendRemoval";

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
export function RemovalLines({ run }: { run: BackendRemovalRun }) {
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
