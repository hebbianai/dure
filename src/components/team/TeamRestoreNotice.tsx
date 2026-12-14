import { ChevronDown, ChevronRight } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { TeamSignAgain } from "@/components/team/TeamSignAgain";
import { Button } from "@/components/ui/button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";
import {
	type LostLine,
	personLabel,
	restoreStatus,
	type ShownRestore,
	tellsAnOwnerCan,
} from "@/lib/team/restoreNotice";
import type {
	TeamNamed,
	TeamNotice,
	TeamOutcome,
	TeamRestored,
	TeamSignedAgain,
} from "@/lib/team/teamModel";

/** Rows shown before "Show all": a copy a month old can miss many. */
const FIRST_ROWS = 3;
/** How long a change kept as it is says so before it leaves the list. */
const KEPT_MS = 2_000;

/** What the Channels view says once the workspace's host was restored from
 * an earlier copy, in its host strip, in place of the line that it shows
 * other members (#1402, the lead's design review). One line folded: what
 * happened, and how many changes that copy is missing; under it, where
 * things stand. Opened, the changes, the first few at once. Restoring a copy
 * is an ordinary thing to do, so it says what changed and blames nobody.
 * Removing asks first, in the row; inviting opens the invite dialog; an
 * owner may keep a change as it is in that copy. */
export function TeamRestoreNotice({
	restored,
	shown,
	outOfDate,
	owner,
	busy,
	notice,
	workspace,
	manages,
	onRemove,
	onInvite,
	onKeep,
	onSign,
}: {
	restored: TeamRestored;
	/** What of it this device did not put away (`shownRestore`). */
	shown: ShownRestore;
	/** Who is in comes from the log this app kept: it may be out of date. */
	outOfDate: boolean;
	owner: boolean;
	busy: boolean;
	notice?: TeamNotice;
	/** Removes `person` again; `done` once it was taken. */
	onRemove(person: TeamNamed, done: () => void): void;
	onInvite(): void;
	/** Keeps the change `id` as it is in that copy: it leaves the list. */
	onKeep(id: string): void;
	/** The workspace's name, as the sheet that signs again says it. */
	workspace: string;
	/** This person manages the workspace from here: their keys can sign. */
	manages: boolean;
	/** Signs again the person's own changes the host lost (#1402, PR 4). */
	onSign(): Promise<TeamOutcome<TeamSignedAgain>>;
}) {
	const { lines } = shown;
	// Open on first sight only for someone with something to do in it.
	const [open, setOpen] = useState(() => lines.some((line) => line.action));
	const [all, setAll] = useState(false);
	const [removing, setRemoving] = useState<string>();
	const [kept, setKept] = useState<readonly string[]>([]);
	const listId = useId();
	const rowId = useId();
	// A question about a change the list no longer has is asked no more.
	const asking = lines.some((line) => line.action && line.id === removing) ? removing : undefined;
	// A change kept as it is says so for a moment, then leaves the list.
	const keep = useRef(onKeep);
	keep.current = onKeep;
	useEffect(() => {
		if (!kept.length) return;
		const timer = setTimeout(() => {
			for (const id of kept) keep.current(id);
			setKept([]);
		}, KEPT_MS);
		return () => clearTimeout(timer);
	}, [kept]);
	const status = restoreStatus(shown, outOfDate);
	const rows = all ? lines : lines.slice(0, FIRST_ROWS);
	const count = lines.length;
	const row = (line: LostLine, index: number) =>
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
						if (person) onRemove(person, () => setRemoving(undefined));
					}}
				/>
			</li>
		) : (
			<li key={line.key} className="flex min-h-6 flex-wrap items-center gap-x-2">
				<span id={`${rowId}-${index}`}>{t(line.text, line.values)}</span>
				{kept.includes(line.id) ? (
					<span className="text-muted-foreground">{t("team.restore.kept")}</span>
				) : (
					line.action && (
						<span className="flex items-center">
							<Button
								type="button"
								size="xs"
								variant="ghost"
								disabled={busy || asking !== undefined}
								aria-describedby={`${rowId}-${index}`}
								onClick={() =>
									line.action?.kind === "remove" ? setRemoving(line.id) : onInvite()
								}
							>
								{t(line.action.kind === "remove" ? "team.restore.remove" : "team.restore.invite")}
							</Button>
							<Button
								type="button"
								size="xs"
								variant="ghost"
								className="text-muted-foreground"
								disabled={busy || asking !== undefined}
								aria-describedby={`${rowId}-${index}`}
								onClick={() => setKept((before) => [...before, line.id])}
							>
								{t("team.restore.keep")}
							</Button>
						</span>
					)
				)}
			</li>
		);
	return (
		<div className="flex min-w-0 flex-col gap-0.5 pb-1">
			<div className="flex flex-wrap items-center gap-x-2">
				{/* Only the heading is read out when the notice comes. */}
				<span role="status">{t("team.restore.heading")}</span>
				{count > 0 && (
					<Button
						type="button"
						size="xs"
						variant="ghost"
						className="-ml-1 gap-1 text-muted-foreground"
						aria-expanded={open}
						aria-controls={listId}
						onClick={() => setOpen((before) => !before)}
					>
						{open ? (
							<ChevronDown aria-hidden="true" className="size-3" />
						) : (
							<ChevronRight aria-hidden="true" className="size-3" />
						)}
						{count === 1 ? t("team.restore.changes.one") : t("team.restore.changes", { count })}
					</Button>
				)}
			</div>
			{shown.cannotTell && <p className="m-0 text-muted-foreground">{t("team.restore.cannotTell")}</p>}
			{status && <p className="m-0 text-muted-foreground">{t(status)}</p>}
			{open && count > 0 && (
				<>
					<ul
						id={listId}
						aria-label={count === 1 ? t("team.restore.changes.one") : t("team.restore.changes", { count })}
						className={
							all
								? "m-0 mt-1 flex max-h-48 list-none flex-col overflow-y-auto p-0"
								: "m-0 mt-1 flex list-none flex-col p-0"
						}
					>
						{rows.map(row)}
					</ul>
					{!all && count > FIRST_ROWS && (
						<Button
							type="button"
							size="xs"
							variant="ghost"
							className="-ml-2 self-start text-muted-foreground"
							onClick={() => setAll(true)}
						>
							{t("team.restore.showAll", { count })}
						</Button>
					)}
					{restored.setAsideRefused && (
						<p className="m-0 text-muted-foreground">{t("team.restore.setAsideRefused")}</p>
					)}
					{tellsAnOwnerCan(restored, owner) && (
						<p className="m-0 text-muted-foreground">{t("team.restore.ownerCan")}</p>
					)}
				</>
			)}
			{/* The person's own changes, after the list the disclosure opens. */}
			<TeamSignAgain
				own={shown.own}
				noOwnerLeft={shown.noOwnerLeft}
				workspace={workspace}
				manages={manages}
				onSign={onSign}
			/>
			{notice && <TeamInlineNotice notice={notice} />}
		</div>
	);
}
