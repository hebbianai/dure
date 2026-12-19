import { CopyableCommand } from "@/components/common/CopyableCommand";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useClockValue } from "@/components/spaces/useNowTick";
import { DureLoader } from "@/components/ui/dure-loader";
import { currentLang, t } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { type PublicDocsSection, publicDocsSectionUrl } from "@/lib/platform/publicDocs";
import { cn } from "@/lib/utils";

/** A link to the docs section that says what to do. */
export interface StepsLink {
	readonly label: string;
	readonly section: PublicDocsSection;
}

/** What a row of Settings → Backends says of its backend, in one line. */
export interface RowLine {
	readonly text: string;
	readonly link?: StepsLink;
	readonly tone?: "progress" | "done" | "waiting" | "failed";
	/** Work under way that no button of the row shows: the line does. */
	readonly spins?: true;
	/** A command `text` names, set whole in the code face. */
	readonly code?: string;
	/** A folder `text` names, whole: broken only where no line holds it. */
	readonly folder?: string;
	/** A Host or jump host `text` names, kept on one line. */
	readonly host?: string;
	/** A command to run next, on its own line to copy, after `text`. */
	readonly command?: string;
}

/** A row's line, under its title, status and button at the row's full width:
 * what it says, the docs it links to, and
 * the command it says to run. */
export function StepLine({ step }: { step: RowLine }) {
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
				name={step.code ?? step.folder ?? step.host}
				className={cn(
					(step.code ?? step.folder) &&
						"rounded-sm bg-surface-sunken px-1 font-mono text-[0.88em]",
					step.folder && "whitespace-normal wrap-anywhere",
				)}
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

/** How long, in whole minutes, or hours from the second one on. */
function waitLabel(minutes: number): string {
	const [value, unit] =
		minutes < 120 ? [minutes, "minute"] : [Math.floor(minutes / 60), "hour"];
	return new Intl.NumberFormat(currentLang(), {
		style: "unit",
		unit,
		unitDisplay: "short",
	}).format(value);
}

/** That a backend waits for the older one to end, with what shows why. */
export function WaitingLine({
	backend,
	server,
}: {
	backend: Extract<BackendStatus, { kind: "waiting" }>;
	server: string;
}) {
	const waited = waitLabel(
		useClockValue((now) =>
			Math.max(1, Math.floor((now - backend.sinceMs) / 60_000)),
		),
	);
	const { previousRelease: release } = backend;
	return (
		<>
			<StepLine
				step={{
					text: t("settings.backends.next.waiting", { waited }),
					tone: "waiting",
				}}
			/>
			<details className="text-xs text-muted-foreground">
				<summary className="cursor-pointer">{t("common.details")}</summary>
				<span className="mt-1.5 flex flex-col items-start gap-1.5">
					<span>
						<KeepWhole
							text={
								release
									? t("settings.backends.next.waitingWhy", {
											server,
											waited,
											release,
										})
									: t("settings.backends.next.waitingWhyUnnamed", {
											server,
											waited,
										})
							}
							name={server}
						/>
					</span>
					<CopyableCommand
						command="dure backend previous"
						wrap
						className="self-stretch"
					/>
				</span>
			</details>
		</>
	);
}

/** What a refused run's CLI said, under Details. */
export function RunDetails({ detail }: { detail: string | undefined }) {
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
