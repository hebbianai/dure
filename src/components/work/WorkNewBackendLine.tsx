import { useState } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { BackendSetupDialog } from "@/components/settings/BackendSetupDialog";
import { actionLine } from "@/components/settings/backendRowSteps";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { WholeWords } from "@/components/ui/whole-words";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { WorkNewBackendSetup } from "@/lib/work/workNewBackendSetup";

export function WorkNewBackendLine({
	host,
	message,
	run,
	profileId,
	disabled,
	onStart,
}: WorkNewBackendSetup & { disabled: boolean; onStart(): void }) {
	const [open, setOpen] = useState(false);
	const close = () => setOpen(false);
	const appVersion = useBackendCompatibilityStore(
		(state) => state.compatibility?.backend?.packageVersion,
	);
	const step = actionLine(run, host.user);
	const text = message ? t(message, { host: host.name }) : step?.text;
	return (
		<Alert
			surface="outline"
			tone="neutral"
			role="status"
			data-slot="work-new-missing-backend"
			className="mb-2"
		>
			<div className="flex flex-wrap items-center justify-between gap-2">
				<div className="flex min-w-0 items-center gap-2 text-muted-foreground">
					{step?.tone === "progress" && <DureLoader decorative />}
					{text && (
						<span className="min-w-0">
							<WholeWords text={text} />
						</span>
					)}
				</div>
				{(message === "work.new.backendPassword" || message === "work.new.backendWindows") && (
					<Button type="button" size="xs" variant="outline" disabled={disabled} onClick={onStart}>
						{t("work.new.startInTerminal")}
					</Button>
				)}
				{profileId && (
					<Button
						type="button"
						size="xs"
						variant="outline"
						onClick={() => setOpen(true)}
					>
						{t("settings.backends.setup.label")}
					</Button>
				)}
			</div>
			{step?.command && <CopyableCommand command={step.command} wrap />}
			{open && profileId && (
				<BackendSetupDialog
					host={host}
					profileId={profileId}
					appVersion={appVersion}
					onClose={close}
					onKeyCard={close}
				/>
			)}
		</Alert>
	);
}
