import { useId, useState } from "react";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";
import { lostLines, personLabel, tellsAnOwnerCan } from "@/lib/team/restoreNotice";
import type { TeamNamed, TeamNotice, TeamRestored } from "@/lib/team/teamModel";

/** What the Channels view says once the workspace's host was put back from
 * an older copy, in its host strip, in place of the line that it shows other
 * members: what
 * that copy is missing, change by change, and what may be done about each.
 * Restoring a copy is an ordinary thing to do, so it says what changed and
 * blames nobody (the lead's ruling on #1402). Removing asks first, in the
 * row; inviting opens the invite dialog. */
export function TeamRestoreNotice({
	restored,
	outOfDate,
	owner,
	manages,
	busy,
	notice,
	onRemove,
	onInvite,
}: {
	restored: TeamRestored;
	/** Who is in comes from the log this app kept: it may be out of date. */
	outOfDate: boolean;
	owner: boolean;
	/** This person manages the workspace from here: the changes it lost may
	 * be made again. */
	manages: boolean;
	busy: boolean;
	notice?: TeamNotice;
	/** Removes `person` again; `done` once it was taken. */
	onRemove(person: TeamNamed, done: () => void): void;
	onInvite(): void;
}) {
	const [removing, setRemoving] = useState<string>();
	const rowId = useId();
	const lines = lostLines(restored, manages);
	// A question about a change the list no longer has is asked no more.
	const asking = lines.some((line) => line.action && line.id === removing) ? removing : undefined;
	return (
		<div className="flex min-w-0 flex-col gap-1 pb-1">
			{/* Only the heading is read out when the notice comes. */}
			<p role="status" className="m-0">
				{t("team.restore.heading")}
			</p>
			{restored.cannotTell && (
				<p className="m-0 text-muted-foreground">
					{t("team.restore.cannotTell")}
				</p>
			)}
			{lines.length > 0 && (
				<>
					<p className="m-0 text-muted-foreground">
						{t("team.restore.missing")}
					</p>
					<ul
						aria-label={t("team.restore.missing")}
						className="m-0 flex max-w-2xl list-none flex-col p-0"
					>
						{lines.map((line, index) =>
							line.action && asking === line.id ? (
								<li key={line.key}>
									<InlineConfirmRow
										question={t("team.flows.settings.removeQuestion", {
											name: personLabel(line.action.person),
										})}
										confirmLabel={t("team.flows.settings.remove")}
										busy={busy}
											// Its text where the rows' text is.
											className="-ml-3"
										onCancel={() => setRemoving(undefined)}
										onConfirm={() => {
											const person = line.action?.person;
											if (person)
												onRemove(person, () => setRemoving(undefined));
										}}
									/>
								</li>
							) : (
								<li key={line.key} className="flex min-h-6 items-center gap-2">
									<span id={`${rowId}-${index}`} className="min-w-0 flex-1">
										{t(line.text, line.values)}
									</span>
									{line.action && (
										<Button
											type="button"
											size="xs"
											variant="ghost"
											disabled={busy || asking !== undefined}
											aria-describedby={`${rowId}-${index}`}
											onClick={() =>
												line.action?.kind === "remove"
													? setRemoving(line.id)
													: onInvite()
											}
										>
											{t(
												line.action.kind === "remove"
													? "team.restore.remove"
													: "team.restore.invite",
											)}
										</Button>
									)}
								</li>
							),
						)}
					</ul>
				</>
			)}
			{restored.sending && (
				<p className="m-0 text-muted-foreground">{t("team.restore.sending")}</p>
			)}
			{outOfDate && (
				<p className="m-0 text-muted-foreground">
					{t("team.restore.outOfDate")}
				</p>
			)}
			{restored.setAsideRefused && (
				<p className="m-0 text-muted-foreground">
					{t("team.restore.setAsideRefused")}
				</p>
			)}
			{tellsAnOwnerCan(restored, owner) && (
				<p className="m-0 text-muted-foreground">
					{t("team.restore.ownerCan")}
				</p>
			)}
			{notice && <TeamInlineNotice notice={notice} />}
		</div>
	);
}
