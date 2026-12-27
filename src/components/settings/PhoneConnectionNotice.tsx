/**
 * Settings → Mobile when phones cannot connect, or their list cannot be
 * read (#1246, design v2 4.6).
 *
 * What is wrong and the actions available, if any, in
 * the page's warn Alert layout (the same card as a failed device removal).
 * Codes and raw reasons stay behind the failure detail affordance, never in
 * the sentence. The causes and their copy are data in `HUB_NOTICES`; these
 * components only draw a notice and run its action. What follows an action
 * arrives as a new host state.
 */

import { TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import {
	CopyFailureDetailsButton,
	FailureDetailsPanel,
	ViewFailureDetailsButton,
} from "@/components/common/FailureDetails";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { HUB_NOTICE_ACTION, type HubHostNotice } from "@/lib/hub/hostState";
import { t } from "@/lib/i18n";
import { homeDir, hubHostAct } from "@/lib/ipc";
import { HUB_NOTICES } from "@/lib/settings/mobilePairing";
import { pathFromHome } from "@/lib/ui/homePath";
import { useOptionalTeamFlows } from "@/components/team/flows/TeamFlowsContext";

/** The notice for why phones cannot connect, as the host task published it. */
export function PhoneConnectionNotice({ notice }: { notice: HubHostNotice }) {
	const copy = HUB_NOTICES[notice.cause];
	const act = HUB_NOTICE_ACTION[notice.cause];
	const hosted = useOptionalTeamFlows()?.snapshot.hosted ?? [];
	const file = "file" in notice ? notice.file : null;
	// The home only shortens a file's path; without it the path is whole.
	const [home, setHome] = useState<string | null>(null);
	const namesFile = file !== null;
	useEffect(() => {
		if (!namesFile) return;
		let alive = true;
		homeDir().then(
			(dir) => alive && setHome(dir),
			() => {},
		);
		return () => {
			alive = false;
		};
	}, [namesFile]);
	return (
		<MobileNotice
			sentence={t(
				copy.sentence,
				file !== null ? { file: pathFromHome(file, home) } : undefined,
			)}
			details={"reason" in notice ? notice.reason : undefined}
			action={act !== null && copy.action !== undefined ? {
				label: t(copy.action),
				run: () => hubHostAct(act),
				confirm: copy.confirm && {
					title: t(copy.confirm.title),
					description: t(copy.confirm.description),
					destructive: copy.confirm.destructive,
					warning:
						copy.resetsIdentity && hosted.length > 0
							? t("team.flows.hosting.startOver", {
									names: hosted.map((each) => each.name).join(t("team.list.separator")),
								})
							: undefined,
				},
			} : undefined}
		/>
	);
}

/** What is wrong, the available actions, and technical details on demand. */
export function MobileNotice({
	sentence,
	details,
	action,
	children,
}: {
	children?: React.ReactNode;
	sentence: string;
	/** What the failure detail affordance copies and shows. */
	details?: string;
	action?: {
		label: string;
		run: () => Promise<void>;
		/** Asked before the action runs. `warning` is what else it costs. */
		confirm?: { title: string; description: string; destructive?: boolean; warning?: string };
	};
}) {
	const [confirming, setConfirming] = useState(false);
	const [busy, setBusy] = useState(false);
	const [failure, setFailure] = useState<string | undefined>();
	const [detailsOpen, setDetailsOpen] = useState(false);
	const shownDetails = [details, failure].filter(Boolean).join("\n");

	const act = async () => {
		if (!action) return;
		setBusy(true);
		setFailure(undefined);
		try {
			await action.run();
		} catch (cause) {
			setFailure(String(cause));
		} finally {
			setBusy(false);
			setConfirming(false);
		}
	};

	return (
		<>
			<Alert
				icon={false}
				tone="warn"
				role="alert"
				className="grid gap-2 text-sm"
			>
				<div className="grid gap-1">
					<p className="font-medium break-words">{sentence}</p>
					{failure !== undefined && (
						<p className="text-muted-foreground">
							{t("settings.mobile.connection.actionFailed")}
						</p>
					)}
				</div>
				<div className="mt-2 flex flex-wrap items-center gap-2 empty:hidden">
					{children}
					{action && (
						<Button
							type="button"
							variant="outline"
							size="sm"
							disabled={busy}
							onClick={() => (action.confirm ? setConfirming(true) : void act())}
						>
							{action.label}
						</Button>
					)}
					{shownDetails && (
						<>
							<CopyFailureDetailsButton details={shownDetails} />
							<ViewFailureDetailsButton
								open={detailsOpen}
								onToggle={() => setDetailsOpen((open) => !open)}
							/>
						</>
					)}
				</div>
				{shownDetails && detailsOpen && (
					<FailureDetailsPanel details={shownDetails} />
				)}
			</Alert>
			{action?.confirm && (
				<Dialog
					open={confirming}
					onOpenChange={(open) => {
						if (!open && !busy) setConfirming(false);
					}}
				>
					<DialogContent showCloseButton={false}>
						<DialogHeader>
							<DialogTitle>{action.confirm.title}</DialogTitle>
							{/* The warning is part of what the dialog says, so assistive
							    tech reads it with the description. */}
							<DialogDescription asChild>
								<div className="flex flex-col gap-3">
									<p className="m-0">{action.confirm.description}</p>
									{action.confirm.warning && (
										<p className="m-0 flex items-baseline gap-1.5 text-status-warn">
											<TriangleAlert aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
											{action.confirm.warning}
										</p>
									)}
								</div>
							</DialogDescription>
						</DialogHeader>
						<DialogActionFooter
							onCancel={() => setConfirming(false)}
							confirmLabel={action.label}
							busy={busy}
							variant={action.confirm.destructive ? "destructive" : "default"}
							onConfirm={() => void act()}
						/>
					</DialogContent>
				</Dialog>
			)}
		</>
	);
}
