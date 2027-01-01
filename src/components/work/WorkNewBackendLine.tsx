import { useState } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { FailedRunDetails } from "@/components/settings/BackendRefusal";
import { BackendSetupDialog } from "@/components/settings/BackendSetupDialog";
import { actionLine } from "@/components/settings/backendRowSteps";
import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { WholeWords } from "@/components/ui/whole-words";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { startsInTerminal, type WorkNewBackendSetup } from "@/lib/work/workNewBackendSetup";
import type { SshHostConfig } from "@/types";

export function WorkNewBackendLine({
	disabled,
	onStart,
	...setup
}: WorkNewBackendSetup & { disabled: boolean; onStart(): void }) {
	const { host, message, run, profileId } = setup;
	const [open, setOpen] = useState(false);
	const [editing, setEditing] = useState<SshHostConfig | null>(null);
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
				{startsInTerminal(setup) && (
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
			{!message && (
				<FailedRunDetails
					run={run}
					host={{ id: host.id, onEdit: () => setEditing(host), onLeave: close }}
				/>
			)}
			{editing && <AddSshHostDialog existing={editing} onClose={() => setEditing(null)} />}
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
