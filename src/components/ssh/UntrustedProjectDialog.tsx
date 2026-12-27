import { ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import type { ProjectTrustRefusal } from "@/lib/spaces/projectAdd";

function reasonText(reason: ProjectTrustRefusal, server: string): string {
	switch (reason) {
		case "other_app":
			return t("ssh.projectUntrusted.otherApp", { server });
		case "older_server":
			return t("ssh.projectUntrusted.olderServer", { server });
		case "shared_folder":
			return t("ssh.projectUntrusted.sharedFolder", { server });
		case "home_folder":
			return t("ssh.projectUntrusted.homeFolder");
		case "unconfirmed_server":
			return t("ssh.projectUntrusted.unconfirmedServer", { server, page: t("settings.nav.servers") });
		case "failed":
			return t("ssh.projectUntrusted.failed", { server });
	}
}

/** The project was added, but the server didn't take that the person trusts its
 * folder (#4448): what that means for the first agent there, and why. */
export function UntrustedProjectDialog({
	server,
	folder,
	reason,
	onDone,
}: {
	server: string;
	folder: string;
	reason: ProjectTrustRefusal;
	onDone: () => void;
}) {
	return (
		<Dialog open onOpenChange={(open) => !open && onDone()}>
			<DialogContent dismiss="none" className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>{t("ssh.projectUntrusted.title")}</DialogTitle>
					<DialogDescription>{t("ssh.projectUntrusted.asksFirst")}</DialogDescription>
				</DialogHeader>
				<div className="grid min-w-0 gap-2 text-xs">
					<p className="break-all font-mono text-muted-foreground">{folder}</p>
					<p>{reasonText(reason, server)}</p>
				</div>
				<DialogFooter>
					<ConfirmationButton onClick={onDone}>{t("common.done")}</ConfirmationButton>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
