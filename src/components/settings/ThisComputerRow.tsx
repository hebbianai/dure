import { useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { SettingRow } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import { t } from "@/lib/i18n";
import {
	checkPreviousBackend,
	endPreviousBackend,
	type PreviousBackend,
	type PreviousBackendCheckName,
} from "@/lib/ipc/durePreviousBackend";
import {
	previousBackendInTheWay,
	previousBackendView,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { formatMoment, momentLabel } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";

const text = (key: string, values?: Record<string, string>) =>
	t(`settings.backends.previous.${key}`, values);

/** This computer in Settings → Backends, shown only while an older Dure
 * backend keeps this app's own from taking over (#1995). It says what stands
 * in the way and, once every check held, offers to end exactly that process.
 * A check that failed is named, with what was recorded and what is there now
 * under Details. An end under way shows each stage here, in every window. */
export function ThisComputerRow() {
	const shown = usePreviousBackendStore((state) => state.shown);
	const [confirming, setConfirming] = useState<string | null>(null);
	const [open, setOpen] = useState(false);
	const [looking, setLooking] = useState(false);
	const view = previousBackendView(shown);
	// The question is about one process: once another is there, or an end runs
	// in any window, it is over, and doesn't come back by itself.
	if (confirming !== null && confirming !== view?.endable) setConfirming(null);
	const { backend, appVersion: app } = shown;
	if (!view) return null;
	const older = backend?.release
		? t("settings.backends.release", { version: backend.release })
		: text("unnamed");
	const busy = shown.underWay || view.line === "updatingData";
	const look = () => {
		setLooking(true);
		// What it finds comes as a change; a look that failed leaves the rest.
		void checkPreviousBackend()
			.catch(() => {})
			.finally(() => setLooking(false));
	};
	return (
		<div data-this-computer={view.line} className="flex flex-col gap-2">
			<SettingRow
				title={text("title")}
				desc={
					<span className="flex flex-col gap-1.5">
						{previousBackendInTheWay(shown) && (
							<span className="font-medium text-status-warn">
								{text("heading")}
							</span>
						)}
						<span
							aria-live="polite"
							className={cn(
								busy && "flex items-center gap-2",
								view.line === "end.failed" && "text-destructive",
							)}
						>
							{busy && <DureLoader decorative />}
							{view.line === "updatingData"
								? t("common.backend.updatingData")
								: text(view.line, {
										older,
										app,
										check: text(`check.${view.failedCheck ?? "changed"}`),
									})}
						</span>
					</span>
				}
			>
				<span className="flex items-center gap-2">
					{view.details && (
						<Button
							size="sm"
							variant="outline"
							aria-expanded={open}
							onClick={() => {
								setOpen(!open);
								if (!open) look();
							}}
						>
							{t("common.details")}
						</Button>
					)}
					{view.endable && (
						<Button
							size="sm"
							variant="outline"
							onClick={() => setConfirming(view.endable)}
						>
							{text("action")}
						</Button>
					)}
				</span>
			</SettingRow>
			{open && view.details && backend && (
				<div
					data-previous-backend-details
					className="flex flex-col gap-3 rounded-md border border-border p-3"
				>
					<BackendFacts backend={backend} />
					<FailedChecks backend={backend} />
					{looking && (
						<p
							aria-live="polite"
							className="flex items-center gap-2 text-xs text-muted-foreground"
						>
							<DureLoader decorative />
							{text("looking")}
						</p>
					)}
				</div>
			)}
			{confirming !== null && backend && (
				<EndDialog
					backend={backend}
					onClose={() => setConfirming(null)}
					onConfirm={() => {
						setConfirming(null);
						setOpen(false);
						void endPreviousBackend(confirming).catch((error) =>
							console.warn("[previous backend] the end did not start", error),
						);
					}}
				/>
			)}
		</div>
	);
}

/** Facts whole, each on its own line. */
function Facts({
	facts,
}: {
	facts: readonly (readonly [string, string | number | null])[];
}) {
	return (
		<dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs text-muted-foreground">
			{facts.map(
				([name, value]) =>
					value && (
						<div key={name} className="contents">
							<dt>{name}</dt>
							<dd className="select-text font-mono wrap-anywhere">{value}</dd>
						</div>
					),
			)}
		</dl>
	);
}

/** Which process it is. */
function BackendFacts({ backend }: { backend: PreviousBackend }) {
	return (
		<Facts
			facts={[
				[text("fact.release"), backend.release],
				[
					text("fact.started"),
					backend.startedAtMs && momentLabel(backend.startedAtMs, Date.now()),
				],
				[text("fact.process"), backend.processId],
				[text("fact.program"), backend.executable],
			]}
		/>
	);
}

/** What a check compared. Its start is a moment, told apart to the
 * millisecond; everything else is as the system names it. */
function compared(check: PreviousBackendCheckName, value: string | null) {
	if (value === null) return text("nothing");
	if (check !== "start" || !/^\d{1,15}$/.test(value)) return value;
	return formatMoment(
		"exact",
		{
			year: "numeric",
			month: "short",
			day: "numeric",
			hour: "numeric",
			minute: "2-digit",
			second: "2-digit",
			fractionalSecondDigits: 3,
		},
		Number(value),
	);
}

/** Each check that failed, with what Dure recorded and what is there now. */
function FailedChecks({ backend }: { backend: PreviousBackend }) {
	return backend.checks.map(
		({ check, ok, ...values }) =>
			!ok && (
				<div key={check} className="flex flex-col gap-1 text-xs">
					<span className="font-medium text-foreground">
						{text(`failed.${check}`)}
					</span>
					{(values.recorded || values.found) && (
						<Facts
							facts={(["recorded", "found"] as const).map((side) => [
								text(side),
								compared(check, values[side]),
							])}
						/>
					)}
				</div>
			),
	);
}

/** Asks before the process is ended: what stops comes first, then which
 * process it is. */
function EndDialog({
	backend,
	onClose,
	onConfirm,
}: {
	backend: PreviousBackend;
	onClose: () => void;
	onConfirm: () => void;
}) {
	return (
		<Dialog open onOpenChange={(open) => !open && onClose()}>
			<DialogContent
				className="sm:max-w-md"
				showCloseButton={false}
				data-end-previous-backend
			>
				<DialogHeader>
					<DialogTitle>{text("dialog.title")}</DialogTitle>
					<DialogDescription className="text-foreground">
						{text("dialog.stops")}
					</DialogDescription>
				</DialogHeader>
				<p className="text-xs text-muted-foreground">{text("dialog.asks")}</p>
				<BackendFacts backend={backend} />
				<DialogActionFooter
					onCancel={onClose}
					confirmLabel={text("dialog.confirm")}
					variant="destructive"
					onConfirm={onConfirm}
				/>
			</DialogContent>
		</Dialog>
	);
}
