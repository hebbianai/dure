import { useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import { t } from "@/lib/i18n";
import type { OrganizationId, TeamNotice } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

/** The one line the Channels view shows while this app's record of what it
 * checked in an organization does not hold, with the way to reset it. The
 * reset asks first, in a dialog that says what goes and what stays; the
 * system asks the person to confirm it's them where it can. */
export function TeamMemoryNotice({
	organization,
	name,
	prompt,
}: {
	organization: OrganizationId;
	name: string;
	prompt: boolean;
}) {
	const { actions } = useTeamChannels();
	const [open, setOpen] = useState(false);
	const [busy, setBusy] = useState(false);
	const [refused, setRefused] = useState<TeamNotice | null>(null);
	const reset = async () => {
		setBusy(true);
		setRefused(null);
		const outcome = await settle(() => actions.resetMemory(organization));
		setBusy(false);
		if (outcome.taken) setOpen(false);
		else setRefused(outcome.notice);
	};
	return (
		<>
			{/* The pane's strip: the tone on the glyph and the one action, on
			    the conversation header's size and insets. */}
			<Alert
				tone="warn"
				surface="strip"
				role="status"
				data-slot="team-memory-notice"
				className="shrink-0 pt-1.5 pr-2 pl-4 text-xs"
				action={
					<Button
						type="button"
						size="xs"
						variant="attention"
						onClick={() => {
							setRefused(null);
							setOpen(true);
						}}
					>
						{t("team.memory.reset")}
					</Button>
				}
			>
				{t("team.memory.notice")}
			</Alert>
			<Dialog open={open} onOpenChange={(next) => !busy && setOpen(next)}>
				<DialogContent
					// Opaque: a decision surface (design/SOUL.md section 4).
					className="bg-glass-pane backdrop-blur-none sm:max-w-md dark:bg-glass-pane"
					dismiss={busy ? "none" : "all"}
					showCloseButton={!busy}
				>
					<DialogHeader>
						<DialogTitle>{t("team.memory.title", { name })}</DialogTitle>
						<DialogDescription>{t("team.memory.forgets")}</DialogDescription>
					</DialogHeader>
					<p className="m-0 text-xs text-muted-foreground">
						{t("team.memory.keeps")}
						{prompt && ` ${t("team.memory.prompt")}`}
					</p>
					{refused && <TeamInlineNotice notice={refused} />}
					<DialogFooter>
						<Button
							type="button"
							variant="ghost"
							disabled={busy}
							onClick={() => setOpen(false)}
						>
							{t("common.cancel")}
						</Button>
						<Button type="button" disabled={busy} onClick={() => void reset()}>
							{busy && <DureLoader decorative />}
							{t("team.memory.confirm")}
						</Button>
					</DialogFooter>
				</DialogContent>
			</Dialog>
		</>
	);
}
