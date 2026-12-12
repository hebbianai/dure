import { ShieldAlert } from "lucide-react";
import { type ReactNode, useRef, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { FormField } from "@/components/common/FormField";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { TeamFlowDialog } from "@/components/team/flows/TeamFlowDialog";
import {
	useFlowRequest,
	useTeamFlows,
} from "@/components/team/flows/TeamFlowsContext";
import { ConfirmationButton } from "@/components/ui/button";
import {
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import type { TeamJoin, TeamLinkPreview } from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { formatJoinCode } from "@/lib/team/flows/workspaceFlows";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { TeamNotice } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { momentLabel } from "@/lib/team/teamTime";

/** What the person must know before they join: the host is trusted with
 * what is said, and with nothing else (D0 section 12, the join screen). */
function HostCanRead({ name }: { name: string }) {
	return (
		<div className="flex gap-2.5 text-xs leading-[18px] text-muted-foreground">
			<ShieldAlert aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
			<p className="m-0">{t("team.flows.join.hostCanRead", { name })}</p>
		</div>
	);
}

/** Paste a link, see whose it is, and start the one join it allows. */
function JoinFromLink() {
	const { actions } = useTeamFlows();
	const { dialog: shown, replace, close } = useTeamFlowsView();
	const [link, setLink] = useState("");
	const [preview, setPreview] = useState<TeamLinkPreview>();
	const [problem, setProblem] = useState<TeamNotice>();
	const [displayName, setDisplayName] = useState("");
	const { busy, notice, run } = useFlowRequest();
	// Only the answer for the text in the field counts.
	const reading = useRef(0);
	const read = async (text: string) => {
		const asked = ++reading.current;
		setPreview(undefined);
		setProblem(undefined);
		if (!text) return;
		const outcome = await settle(() => actions.readLink(text));
		if (asked !== reading.current) return;
		if (outcome.taken) setPreview(outcome.invite);
		else setProblem(outcome.notice);
	};
	const ready = preview !== undefined && displayName.trim() !== "";
	const join = () => {
		if (!ready) return;
		void run(
			() => actions.join(link, displayName.trim()),
			// The join's progress takes the place of this form, and of
			// nothing opened since.
			({ join }) => replace(shown, { kind: "join", join }),
		);
	};
	return (
		<>
			<DialogHeader>
				<DialogTitle>{t("team.flows.join.title")}</DialogTitle>
				<DialogDescription>
					{t("team.flows.join.description")}
				</DialogDescription>
			</DialogHeader>
			{/* The notice is a paragraph of its own, so it sits beside the
			field rather than in its error line, which is one too. */}
			<div className="grid gap-2">
				<FormField label={t("team.flows.join.link")}>
					<Input
						autoFocus
						value={link}
						readOnly={busy}
						spellCheck={false}
						placeholder="dure-team:1?i=…"
						className="font-mono"
						onChange={(event) => {
							const text = event.target.value.trim();
							setLink(text);
							void read(text);
						}}
					/>
				</FormField>
				{problem && <TeamInlineNotice notice={problem} />}
			</div>
			{preview && (
				<>
					<div className="grid gap-0.5">
						{/* Whole, however long: the joiner decides on it. */}
						<p className="m-0 break-words text-sm font-medium text-sidebar-foreground">
							{preview.organizationName}
						</p>
						<p className="m-0 text-meta text-muted-foreground">
							{t("team.flows.join.invitedBy", {
								name: preview.inviterName,
								time: momentLabel(preview.expiresAtMs, Date.now()),
							})}
						</p>
					</div>
					<FormField
						label={t("team.flows.yourName")}
						description={t("team.flows.join.yourNameHint", {
							name: preview.organizationName,
						})}
					>
						<Input
							value={displayName}
							maxLength={80}
							readOnly={busy}
							onChange={(event) => setDisplayName(event.target.value)}
							onKeyDown={(event) => {
								if (event.key === "Enter" && !event.nativeEvent.isComposing)
									join();
							}}
						/>
					</FormField>
					<HostCanRead name={preview.organizationName} />
				</>
			)}
			{notice && <TeamInlineNotice notice={notice} />}
			<DialogActionFooter
				onCancel={close}
				confirmLabel={t("team.flows.join.confirm")}
				busyLabel={t("team.flows.join.joining")}
				busy={busy}
				disabled={!ready}
				onConfirm={join}
			/>
		</>
	);
}

/** The number to read out, large enough to read across a table. */
function JoinCode({ code }: { code: string }) {
	return (
		<p
			aria-label={t("team.flows.join.codeLabel", {
				code: formatJoinCode(code),
			})}
			className="m-0 py-2 text-center text-3xl font-semibold tracking-[0.12em] text-foreground tabular-nums"
		>
			{formatJoinCode(code)}
		</p>
	);
}

/** What the join waits for once the person has confirmed the match. */
function Waiting({ children }: { children: ReactNode }) {
	return (
		<p
			role="status"
			className="m-0 flex items-center justify-center gap-1.5 text-xs text-muted-foreground"
		>
			<DureLoader decorative size={14} />
			{children}
		</p>
	);
}

/** A join under way, from the request to joined or ended. */
function JoinProgressView({ join }: { join: TeamJoin }) {
	const { actions } = useTeamFlows();
	const close = useTeamFlowsView((view) => view.close);
	const selectOrganization = useChannelsView((view) => view.selectOrganization);
	const { busy, notice, run } = useFlowRequest();
	const { organizationName: name, inviterName: inviter, progress } = join;
	const finish = () => {
		actions.dismissJoin(join.id);
		close();
	};
	const stop = () => void run(() => actions.cancelJoin(join.id));
	const keepWaiting = (
		<DialogActionFooter
			cancelLabel={t("team.flows.join.stop")}
			onCancel={stop}
			confirmLabel={t("common.close")}
			busy={busy}
			onConfirm={close}
		/>
	);
	switch (progress.stage) {
		case "joining":
		case "waiting":
			return (
				<>
					<DialogHeader>
						<DialogTitle>
							{progress.stage === "joining"
								? t("team.flows.join.joiningTitle", { name })
								: t("team.flows.join.waitingTitle", { name: inviter })}
						</DialogTitle>
						<DialogDescription>
							{progress.stage === "joining"
								? t("team.flows.join.joiningDescription", { name })
								: t("team.flows.join.waitingDescription", { name: inviter })}
						</DialogDescription>
					</DialogHeader>
					{notice && <TeamInlineNotice notice={notice} />}
					{keepWaiting}
				</>
			);
		case "code":
			return (
				<>
					<DialogHeader>
						<DialogTitle>
							{t("team.flows.join.codeTitle", { name: inviter })}
						</DialogTitle>
						<DialogDescription>
							{t("team.flows.join.codeDescription", { name: inviter })}
						</DialogDescription>
					</DialogHeader>
					<JoinCode code={progress.code} />
					{/* Nothing says the inviter admitted them before they confirm
					    the match themselves: a host, or someone who changed the
					    link, can make "admitted" true; only their own check
					    stops it (5.5, 5.6). */}
					{progress.matched && (
						<Waiting>
							{t("team.flows.join.admitting", { name: inviter })}
						</Waiting>
					)}
					{notice && <TeamInlineNotice notice={notice} />}
					{progress.matched ? (
						keepWaiting
					) : (
						<DialogActionFooter
							cancelLabel={t("team.flows.join.noMatch")}
							onCancel={stop}
							confirmLabel={t("team.flows.join.matched", { name: inviter })}
							busyLabel={t("team.flows.confirming")}
							busy={busy}
							onConfirm={() => void run(() => actions.confirmMatch(join.id))}
						/>
					)}
				</>
			);
		case "joined":
			return (
				<>
					<DialogHeader>
						<DialogTitle>
							{t("team.flows.join.joinedTitle", { name })}
						</DialogTitle>
						<DialogDescription>
							{t("team.flows.join.joinedDescription", { name: inviter })}
						</DialogDescription>
					</DialogHeader>
					<DialogFooter>
						<ConfirmationButton
							onClick={() => {
								selectOrganization(progress.organization);
								finish();
							}}
						>
							{t("team.flows.join.open", { name })}
						</ConfirmationButton>
					</DialogFooter>
				</>
			);
		case "ended":
			return (
				<>
					<DialogHeader>
						<DialogTitle>
							{t("team.flows.join.endedTitle", { name })}
						</DialogTitle>
					</DialogHeader>
					<TeamInlineNotice notice={{ reason: progress.reason }} />
					<DialogFooter>
						<ConfirmationButton variant="glass" onClick={finish}>
							{t("common.close")}
						</ConfirmationButton>
					</DialogFooter>
				</>
			);
	}
}

/** Join a workspace from an invite link: the join screen of D0 5.1 to 5.5.
 * A join keeps going when this closes; its row beside the workspaces
 * opens it again. */
export function TeamJoinDialog({ join }: { join?: string }) {
	const { snapshot } = useTeamFlows();
	const running =
		join === undefined
			? undefined
			: snapshot.joins.find((each) => each.id === join);
	return (
		<TeamFlowDialog>
			{running ? <JoinProgressView join={running} /> : <JoinFromLink />}
		</TeamFlowDialog>
	);
}
