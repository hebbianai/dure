import { X } from "lucide-react";
import type { MouseEvent } from "react";
import { WhatsNewEntries } from "@/components/common/WhatsNewEntries";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Disclosure } from "@/components/ui/disclosure";
import { IconButton } from "@/components/ui/icon-button";
import { resolveText, t } from "@/lib/i18n";
import {
	performUpdateNoticeAction,
	type UpdateNoticeSnapshot,
} from "@/lib/updates/updateNotice";

/** The same source-owned action in transient notices and persistent settings. */
export function UpdateNoticeCard({
	notice,
	onDismiss,
}: {
	notice: UpdateNoticeSnapshot["notices"][number];
	onDismiss?: () => void;
}) {
	// Start and Cancel take each other's place: the second click of a
	// double-click on one must not press the other.
	const onPress = (run: () => void) => (event: MouseEvent) => {
		if (event.detail < 2) run();
	};
	return (
		// The floating card's chrome (FLOATING_CARD): the menu material and
		// shadow on the pane radius, the same material the brief toasts wear.
		// It was shadcn's popover/border/shadow-lg/rounded-xl (owner request
		// 2026-09-10), then the opaque pane fill, and on 2026-09-13 the menu
		// material, since over a pane the opaque fill vanished. The filled
		// primary button stays, as in the dialogs' confirm. The close is the
		// family's IconButton.
		<section className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}>
			<div className="flex items-start gap-3">
				<div className="min-w-0 flex-1">
					<h2 className="text-base font-semibold">{resolveText(notice.title)}</h2>
					<p className="mt-3 text-sm text-muted-foreground">
						{resolveText(notice.description)}
					</p>
					<p className="mt-2 text-xs text-muted-foreground">{resolveText(notice.impact)}</p>
				</div>
				{onDismiss ? (
					<IconButton
						title={t("common.close")}
						showTooltip={false}
						className="-my-1 -mr-1"
						onClick={onDismiss}
					>
						<X />
					</IconButton>
				) : null}
			</div>
			{notice.appRelease?.whatsNew ? (
				// It names both versions, which is all that the details say.
				<Disclosure defaultOpen className="mt-3" label={t("platform.whatsNew.title")}>
					<WhatsNewEntries
						version={notice.appRelease.version}
						{...notice.appRelease.whatsNew}
						className="max-h-[min(20rem,35vh)]"
					/>
				</Disclosure>
			) : notice.details ? (
				<Disclosure className="mt-3" label={t("common.details")}>
					<p className="max-h-32 overflow-auto whitespace-pre-wrap break-words text-muted-foreground">
						{resolveText(notice.details)}
					</p>
				</Disclosure>
			) : null}
			{notice.error ? (
				<p
					role="alert"
					className="mt-3 max-h-24 select-text overflow-auto break-words text-xs text-destructive"
				>
					{resolveText(notice.error)}
				</p>
			) : null}
			{notice.progress ? (
				<div className="mt-3 space-y-1.5">
					<p role="status" className="text-xs text-muted-foreground">{resolveText(notice.progress.label)}</p>
					{notice.progress.percent !== undefined ? (
						<progress
							aria-label={resolveText(notice.progress.label)}
							value={notice.progress.percent}
							max={100}
							className="h-1 w-full appearance-none overflow-hidden rounded-full bg-muted [&::-webkit-progress-bar]:bg-muted [&::-webkit-progress-value]:bg-foreground [&::-moz-progress-bar]:bg-foreground"
						/>
					) : null}
				</div>
			) : null}
			{notice.phase === "running" && notice.cancel ? (
				<Button
					type="button"
					size="lg"
					variant="outline"
					className="mt-4 w-full"
					onClick={onPress(notice.cancel)}
				>
					{t("common.cancel")}
				</Button>
			) : (
				<Button
					type="button"
					size="lg"
					className="mt-4 w-full"
					disabled={notice.phase === "running" || notice.primaryAction.disabled}
					onClick={onPress(() => void performUpdateNoticeAction(notice.sourceRef))}
				>
					{resolveText(
						notice.phase === "running"
							? notice.primaryAction.progressLabel
							: notice.primaryAction.label,
					)}
				</Button>
			)}
		</section>
	);
}
