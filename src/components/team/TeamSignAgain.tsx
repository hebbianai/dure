import { useState } from "react";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import { byLabel } from "@/lib/team/restoreNotice";
import type {
	TeamNotice,
	TeamOutcome,
	TeamOwnAgain,
	TeamOwnChange,
	TeamSignedAgain,
} from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

/** What the restore notice says of the person's own changes the host lost
 * (#1402, PR 4): how many, and "Sign them again…", which opens a sheet that
 * lists them as they will be signed and what can't be, with why. The
 * system's prompt then names every change once more; this sheet asks
 * nothing itself. Or why the person can't sign them: they are no owner
 * there, or nobody is. */
export function TeamSignAgain({
	own,
	noOwnerLeft,
	workspace,
	manages,
	onSign,
}: {
	own?: TeamOwnAgain;
	noOwnerLeft: boolean;
	workspace: string;
	/** This person manages the workspace from here: their keys can sign. */
	manages: boolean;
	onSign(): Promise<TeamOutcome<TeamSignedAgain>>;
}) {
	const [open, setOpen] = useState(false);
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	/** What came of signing when it did not all go: the sheet stays, and
	 * says what went and why the rest did not (the lead's review of #1904). */
	const [came, setCame] = useState<TeamSignedAgain>();
	const sign = async () => {
		setBusy(true);
		setNotice(undefined);
		setCame(undefined);
		const outcome = await settle(onSign);
		setBusy(false);
		if (!outcome.taken) setNotice(outcome.notice);
		else if (outcome.unsigned || outcome.stopped || outcome.moved) setCame(outcome);
		else setOpen(false);
	};
	const show = (opened: boolean) => {
		setNotice(undefined);
		setCame(undefined);
		setOpen(opened);
	};
	return (
		<>
			{noOwnerLeft && <p className="m-0 text-muted-foreground">{t("team.restore.noOwnerLeft")}</p>}
			{own?.state === "unread" && <p className="m-0 text-muted-foreground">{t("team.restore.own.unread")}</p>}
			{own?.state === "notAnOwner" && (
				<p className="m-0 text-muted-foreground">
					{own.back?.by === "owner"
						? t("team.restore.own.backBy", { owner: byLabel(own.back.owner) })
						: own.back?.by === "newInvite"
							? t("team.restore.own.newInvite")
							: t("team.restore.own.notAnOwner")}
				</p>
			)}
			{own?.state === "sign" && (
				<p className="m-0 flex flex-wrap items-center gap-x-2">
					<span>
						{own.changes.length === 0
							? t("team.restore.own.cannotOnly")
							: own.changes.length === 1
								? t("team.restore.own.count.one")
								: t("team.restore.own.count", { count: own.changes.length })}
					</span>
					{(own.changes.length === 0 || manages) && (
						<Button type="button" size="xs" variant="ghost" className="-ml-1" onClick={() => show(true)}>
							{own.changes.length === 0
								? t("team.restore.own.why")
								: own.changes.length === 1
									? t("team.restore.own.sign.one")
									: t("team.restore.own.sign")}
						</Button>
					)}
				</p>
			)}
			{own?.state === "sign" && (
				<Dialog open={open} onOpenChange={(opened) => !busy && show(opened)}>
					<DialogContent className="sm:max-w-md">
						<DialogHeader>
							<DialogTitle>{t("team.restore.sheet.title")}</DialogTitle>
							<DialogDescription>{t("team.restore.sheet.description", { workspace })}</DialogDescription>
						</DialogHeader>
						{own.changes.length > 0 && (
							<ul className="m-0 flex list-none flex-col gap-1 p-0 text-sm">
								{own.changes.map((change) => (
									<li key={`${change.kind}:${change.person.principal}`}>
										<ChangeLine change={change} />
									</li>
								))}
							</ul>
						)}
						{own.cannot.length > 0 && (
							<section className="flex flex-col gap-1.5">
								<h3 className="m-0 text-xs font-medium text-muted-foreground">
									{t("team.restore.sheet.cannot")}
								</h3>
								<ul className="m-0 flex list-none flex-col gap-1.5 p-0 text-sm">
									{own.cannot.map(({ change, why }) => (
										<li key={`${change.kind}:${change.person.principal}`} className="flex flex-col">
											<ChangeLine change={change} />
											<span className="text-xs text-muted-foreground">{t(`team.restore.why.${why}`)}</span>
										</li>
									))}
								</ul>
							</section>
						)}
						{notice && <TeamInlineNotice notice={notice} />}
						{came && (
							<div role="status" className="flex flex-col gap-1.5 text-sm text-muted-foreground">
								{came.signed > 0 && (
									<p className="m-0">
										{came.signed === 1
											? t("team.restore.sheet.went.one")
											: t("team.restore.sheet.went", { count: came.signed })}
									</p>
								)}
								{came.moved && <p className="m-0">{t("team.restore.sheet.moved")}</p>}
								{came.unsigned && <p className="m-0">{t(`team.restore.sheet.unsigned.${came.unsigned}`)}</p>}
								{came.stopped && <TeamInlineNotice notice={came.stopped} />}
							</div>
						)}
						<DialogFooter>
							<Button type="button" variant="ghost" disabled={busy} onClick={() => show(false)}>
								{t("common.cancel")}
							</Button>
							{own.changes.length > 0 && manages && (
								<Button type="button" disabled={busy} onClick={() => void sign()}>
									{t("team.restore.sheet.confirm")}
								</Button>
							)}
						</DialogFooter>
					</DialogContent>
				</Dialog>
			)}
		</>
	);
}

/** One change as it will be signed: what is done, by handle, then the
 * display name the log has for them. */
function ChangeLine({ change }: { change: TeamOwnChange }) {
	const handle = `@${change.person.handle}`;
	const what =
		change.kind === "removal"
			? t("team.restore.sheet.remove", { handle })
			: t(`team.restore.sheet.admit.${change.role ?? "unknown"}`, { handle });
	return (
		<span>
			{what}
			{change.person.name && <span className="ml-1.5 text-muted-foreground">{change.person.name}</span>}
		</span>
	);
}
