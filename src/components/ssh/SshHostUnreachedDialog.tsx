import { useRef } from "react";
import { ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import type { SshHostRemovalPlan } from "@/lib/agents/sshHostRemovalPlan";
import { t } from "@/lib/i18n";

/** The Host was kept: its server could not be reached to stop its agents. One
 * that is gone for good can be removed from this app alone. Keeping it is the
 * default, and what closing this does. */
export function SshHostUnreachedDialog({
	plan,
	busy,
	onKeep,
	onRemoveFromAppOnly,
}: {
	plan: SshHostRemovalPlan;
	busy: boolean;
	onKeep: () => void;
	onRemoveFromAppOnly: () => void;
}) {
	const keepRef = useRef<HTMLButtonElement>(null);
	const count = plan.agents.length;
	return (
		<Dialog open onOpenChange={(open) => !open && !busy && onKeep()}>
			<DialogContent
				className="sm:max-w-md"
				showCloseButton={false}
				dismiss={busy ? "none" : "all"}
				onOpenAutoFocus={(event) => {
					event.preventDefault();
					keepRef.current?.focus();
				}}
			>
				<DialogHeader>
					<DialogTitle>{t("ssh.removeHost.failedTitle")}</DialogTitle>
					<DialogDescription className="break-words">
						{t(
							count === 1
								? "ssh.removeHost.unreachedOne"
								: "ssh.removeHost.unreachedMany",
							{ name: plan.scope.host?.name ?? plan.hostId, count },
						)}
					</DialogDescription>
				</DialogHeader>
				<DialogFooter>
					<ConfirmationButton
						variant="glass"
						disabled={busy}
						onClick={onRemoveFromAppOnly}
					>
						{busy && <DureLoader decorative />}
						{t("ssh.removeHost.fromAppOnly")}
					</ConfirmationButton>
					<ConfirmationButton ref={keepRef} disabled={busy} onClick={onKeep}>
						{t("ssh.removeHost.keep")}
					</ConfirmationButton>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
