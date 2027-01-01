import { Pencil } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { LINGERING_FIX_COMMAND } from "../../../cli/lib/host-lingering.mjs";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { asksForAnotherKey, refusalStep } from "@/components/settings/BackendRefusal";
import { RunDetails, StepLine } from "@/components/settings/BackendRowLine";
import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import { ErrorText } from "@/components/ui/error-text";
import { t } from "@/lib/i18n";
import {
	type BackendSetupCheck,
	checkDureBackendSetup,
} from "@/lib/ipc/dureBackendActions";
import {
	backendActionFailure,
	backendActionFailureIsFact,
	noteBackendSetupChecked,
	startBackendSetup,
} from "@/lib/platform/backendActions";
import { askOnSshKeyCard } from "@/lib/ssh/sshHostTrust";
import { formatSize } from "@/lib/usage/systemResources";
import type { SshHostConfig } from "@/types";

/** Asks before setting a backend up on `host`, as profile `profileId`: it
 * checks the Host first and says the room the install needs there, that the
 * install first asks a Host whose agents stop at logout to keep them running,
 * and what it adds. A Host that can't take this release is refused here, and
 * its row keeps the reason. */
export function BackendSetupDialog({
	host,
	profileId,
	appVersion,
	onClose,
	onKeyCard,
}: {
	host: SshHostConfig;
	profileId: string;
	appVersion: string | undefined;
	onClose: () => void;
	/** The Host's key waits on its card, with its fingerprint: the dialog and
	 * Settings give way to it. */
	onKeyCard: () => void;
}) {
	const [check, setCheck] = useState<BackendSetupCheck | null>(null);
	// Only the latest check speaks, and none once the dialog has closed.
	const latest = useRef(0);
	const runCheck = useCallback(() => {
		const mine = ++latest.current;
		setCheck(null);
		void checkDureBackendSetup(host.id, profileId).then((checked) => {
			if (latest.current !== mine) return;
			setCheck(checked);
			if (checked.kind === "checked")
				noteBackendSetupChecked(host.id, checked);
		});
	}, [host.id, profileId]);
	useEffect(() => {
		runCheck();
		return () => {
			latest.current += 1;
		};
	}, [runCheck]);
	// Connect asks the person on the Host's key card, as a refused connection
	// does; nothing is trusted here. A key trusted meanwhile is checked again.
	const [asking, setAsking] = useState(false);
	const askForKey = async () => {
		setAsking(true);
		const card = await askOnSshKeyCard(host);
		setAsking(false);
		if (card.state === "waiting") onKeyCard();
		else runCheck();
	};

	// Another key for the Host is checked as soon as it is saved.
	const [editing, setEditing] = useState(false);

	// Why the host can't take this release, or why it couldn't be checked.
	const failure =
		check?.kind === "refused"
			? backendActionFailure("setup", check)
			: check?.refusal
				? backendActionFailure("setup", check.refusal)
				: null;
	const unchecked = check?.kind === "refused";
	const step = unchecked ? refusalStep("setup", failure, check.login) : undefined;
	const ready = check?.kind === "checked" && check.refusal === null;
	const values = { host: host.name, user: host.user, version: appVersion ?? "" };
	if (editing)
		return (
			<AddSshHostDialog
				existing={host}
				onClose={() => {
					setEditing(false);
					runCheck();
				}}
			/>
		);
	return (
		<Dialog open onOpenChange={(open) => !open && onClose()}>
			<DialogContent
				className="sm:max-w-md"
				showCloseButton={false}
				data-backend-setup-dialog={
					check === null ? "checking" : ready ? "ready" : "refused"
				}
			>
				<DialogHeader>
					<DialogTitle>
						{t("settings.backends.setup.dialog.title", values)}
					</DialogTitle>
					<DialogDescription>
						{t("settings.backends.setup.dialog.service", values)}
					</DialogDescription>
				</DialogHeader>
				<div className="flex flex-col gap-3 text-xs text-muted-foreground">
					{check === null && (
						<p className="flex items-center gap-2" aria-live="polite">
							<DureLoader decorative />
							{t("settings.backends.setup.dialog.checking", values)}
						</p>
					)}
					{check?.kind === "checked" && check.neededBytes !== null && (
						<p className="text-foreground">
							{check.freeBytes === null
								? t("settings.backends.setup.dialog.spaceUnknown", {
										...values,
										needed: formatSize(check.neededBytes),
									})
								: t("settings.backends.setup.dialog.space", {
										...values,
										needed: formatSize(check.neededBytes),
										free: formatSize(check.freeBytes),
									})}
						</p>
					)}
					{ready && check.stopsAtLogout && (
						<div className="flex flex-col gap-1.5">
							<p className="text-foreground">
								{t("settings.backends.setup.dialog.lingering", values)}
							</p>
							<CopyableCommand command={LINGERING_FIX_COMMAND} wrap />
						</div>
					)}
					{failure === "hostKey" ? (
						// A new Host's first step, not a failure.
						<p className="text-foreground">
							{t("settings.backends.setup.dialog.hostKey", values)}
						</p>
					) : failure !== null && backendActionFailureIsFact(failure) ? (
						<p className="text-foreground">
							{t(`settings.backends.setup.failed.${failure}`)}
						</p>
					) : unchecked ? (
						<ErrorText>
							{t("settings.backends.setup.dialog.checkFailed", values)}
							{failure !== "other" &&
								` ${t(`settings.backends.setup.failed.${failure}`)}`}
						</ErrorText>
					) : (
						failure !== null && (
							<ErrorText>{t(`settings.backends.setup.failed.${failure}`)}</ErrorText>
						)
					)}
					{step ? (
						<StepLine step={step} />
					) : (
						unchecked && failure !== "hostKey" && <RunDetails detail={check.message} />
					)}
					{unchecked && asksForAnotherKey(check.login) && (
						<Button size="sm" variant="outline" className="self-start" onClick={() => setEditing(true)}>
							<Pencil className="size-3" />
							{t("ssh.hosts.edit")}
						</Button>
					)}
					<p>{t("settings.backends.setup.dialog.account", values)}</p>
				</div>
				{failure === "hostKey" ? (
					<DialogActionFooter
						onCancel={onClose}
						confirmLabel={t("settings.backends.setup.dialog.connect")}
						busyLabel={t("settings.backends.setup.dialog.connect")}
						busy={asking}
						onConfirm={() => void askForKey()}
					/>
				) : check?.kind === "refused" ? (
					<DialogActionFooter
						onCancel={onClose}
						confirmLabel={t("settings.backends.setup.dialog.retry")}
						onConfirm={runCheck}
					/>
				) : (
					<DialogActionFooter
						onCancel={onClose}
						confirmLabel={t("settings.backends.setup.dialog.confirm")}
						busyLabel={t("settings.backends.setup.dialog.confirm")}
						busy={check === null}
						disabled={!ready}
						onConfirm={() => {
							void startBackendSetup(host.id, profileId);
							onClose();
						}}
					/>
				)}
			</DialogContent>
		</Dialog>
	);
}
