import { FilePath } from "@/components/common/FilePath";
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
import { openSettingsPage } from "@/lib/settings/settingsBus";
import type { ProjectTrustRefusal, UntrustedProject } from "@/lib/spaces/projectAdd";
import { visiblePath } from "@/lib/ui/visibleText";

/** An answer there counts for that folder alone, not for its worktrees. */
const ASKED_IN_EACH_WORKTREE: ReadonlySet<ProjectTrustRefusal> = new Set(["shared_folder", "home_folder"]);
/** What the server's row in Settings can put right. */
const MENDED_IN_SETTINGS: ReadonlySet<ProjectTrustRefusal> = new Set([
	"no_host_key",
	"older_server",
	"unconfirmed_server",
]);

function whenAsked(reason: ProjectTrustRefusal): string {
	if (ASKED_IN_EACH_WORKTREE.has(reason)) return t("ssh.projectUntrusted.asksEach");
	// Some providers there may have it on record.
	if (reason === "failed") return t("ssh.projectUntrusted.mayAsk");
	return t("ssh.projectUntrusted.asksFirst");
}

function reasonText(reason: ProjectTrustRefusal, server: string): string {
	switch (reason) {
		case "other_app":
			return t("ssh.projectUntrusted.otherApp", {
				server,
				trust: t("agents.folderTrust.trust"),
				replace: t("agents.folderTrust.replace"),
			});
		case "late_answer":
			return t("ssh.projectUntrusted.lateAnswer", { server });
		case "other_window":
			return t("ssh.projectUntrusted.otherWindow");
		case "no_host_key":
			return t("settings.backends.next.notPinned");
		case "older_server":
			return t("ssh.projectUntrusted.olderServer", { server });
		case "shared_folder":
			return t("ssh.projectUntrusted.sharedFolder", { server });
		case "home_folder":
			return t("ssh.projectUntrusted.homeFolder");
		case "unconfirmed_server":
			return t("ssh.projectUntrusted.unconfirmedServer", { server });
		case "failed":
			return t("ssh.projectUntrusted.failed", { server });
	}
}

/** The project was added, but the server didn't take that the person trusts its
 * folder (#4448): what that means for the agents there, and why. */
export function UntrustedProjectDialog({
	server,
	folder,
	untrusted: { reason, profileId },
	onDone,
	onLeave,
}: {
	server: string;
	folder: string;
	untrusted: UntrustedProject;
	onDone: () => void;
	/** Done, and out of what is under the dialog too, to show Settings. */
	onLeave: () => void;
}) {
	return (
		<Dialog open onOpenChange={(open) => !open && onDone()}>
			<DialogContent dismiss="none" className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>{t("ssh.projectUntrusted.title")}</DialogTitle>
					<DialogDescription>{whenAsked(reason)}</DialogDescription>
				</DialogHeader>
				<div className="grid min-w-0 gap-2 text-xs">
					<p>
						<FilePath path={visiblePath(folder)} className="text-xs text-muted-foreground" />
					</p>
					<p className="break-words">{reasonText(reason, server)}</p>
				</div>
				<DialogFooter>
					{MENDED_IN_SETTINGS.has(reason) && (
						<ConfirmationButton
							variant="glass"
							onClick={() => {
								onLeave();
								openSettingsPage("backends", { server: profileId });
							}}
						>
							{t("ssh.projectUntrusted.openServers")}
						</ConfirmationButton>
					)}
					<ConfirmationButton autoFocus onClick={onDone}>
						{t("common.done")}
					</ConfirmationButton>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
