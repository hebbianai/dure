import { FolderInput } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useServerName } from "@/components/agents/useFolderQuestionNames";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { KeepWhole } from "@/components/common/KeepWhole";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { ErrorText } from "@/components/ui/error-text";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { agentProjectMoveFailure } from "@/lib/agents/agentProjectMoveFailure";
import { useAgentMenuEntry } from "@/components/agents/AgentMenuEntry";
import { localAgentProjectMovePort } from "@/lib/agents/agentProjectMovePort";
import {
	openAgentProjectMove,
	useAgentProjectMoveRequest,
} from "@/lib/agents/agentProjectMoveRequest";
import type {
	AgentProjectMovePort,
	PreparedAgentProjectMove,
} from "@/lib/agents/agentProjectMoveTypes";
import { t } from "@/lib/i18n";
import type { AgentProjectMovePlan } from "@/lib/ipc/dureAgentProjectMove";
import {
	keptForProjects,
	isProjectAccountsMoveWidens,
	isProjectAccountsNotAllowed,
	projectAccountsGoesByOtherApp,
	runWithManualMoveOverride,
} from "@/lib/ipc/dureProjectAccounts";
import { isMainWindow } from "@/lib/workspace/window/windows";

interface AgentProjectMoveEntryOptions {
	disabled?: boolean;
	/** Shown instead of the title while `disabled`, when the caller says why. */
	disabledTitle?: string;
	/** Reads why no move of this Agent can work now, by the move contract's
	 * code. Asked as the pointer or focus reaches the entry, which it then
	 * disables with that reason (#3893). */
	readRefusal?(): Promise<string | null>;
}

interface AgentProjectMoveDialogOptions {
	/** Decides where the move runs. */
	port: AgentProjectMovePort;
	onBusyChange?(busy: boolean): void;
}

/** Whether an entry that offers the move can be chosen, and why not. */
function useAgentProjectMoveRefusal({ disabled, disabledTitle, readRefusal }: AgentProjectMoveEntryOptions) {
	const [refused, setRefused] = useState<string>();
	const asked = useRef(0);
	return {
		disabled: disabled || !!refused,
		reason: disabled ? disabledTitle : refused,
		/** Reads anew why no move can work now; before the entry is chosen. */
		ask: async () => {
			if (!readRefusal || disabled) return;
			const ask = ++asked.current;
			const code = await readRefusal();
			if (ask === asked.current)
				setRefused(code ? agentProjectMoveFailure({ code }).message : undefined);
		},
	};
}

/** One Agent's move and its dialog. */
function useAgentProjectMoveDialog({ port, onBusyChange }: AgentProjectMoveDialogOptions) {
	const [open, setOpen] = useState(false);
	const [busy, setBusy] = useState(false);
	const [prepared, setPrepared] = useState<PreparedAgentProjectMove>();
	// The last list seen, so a choice still reads while a refusal prepares anew.
	const [projects, setProjects] = useState<PreparedAgentProjectMove["projects"]>([]);
	const [projectId, setProjectId] = useState("");
	const [plan, setPlan] = useState<AgentProjectMovePlan>();
	const [error, setError] = useState<{
		message: string;
		underWay?: true;
		limit?: true;
		commands?: readonly string[];
	}>();
	const [attempted, setAttempted] = useState(false);
	const [repairAvailable, setRepairAvailable] = useState(false);
	const [outsideConfirm, setOutsideConfirm] = useState<{
		readonly kind: "not_allowed" | "widens";
		readonly keptFor?: string;
		readonly projectId: string;
		readonly otherApp?: boolean;
	}>();
	const finish = () => {
		setOpen(false);
		setPrepared(undefined);
		setPlan(undefined);
		setProjectId("");
		setAttempted(false);
		setRepairAvailable(false);
		setOutsideConfirm(undefined);
		setError(undefined);
	};
	const prepare = async () => {
		const next = await port.prepare();
		setPrepared(next);
		setProjects(next.projects);
		// A project the backend no longer lists can't stay chosen.
		setProjectId((id) =>
			next.projects.some((project) => project.id === id) ? id : "",
		);
		if (next.recoveredPlan) {
			setPlan(next.recoveredPlan);
			setProjectId(next.recoveredPlan.workspaceMove.targetProject.projectId);
			setAttempted(true);
			setRepairAvailable(next.recoveredStatus === "repair_required");
		}
	};
	const target =
		projects.find((project) => project.id === projectId)?.displayName ??
		plan?.workspaceMove.targetWorkspace.rootPath ??
		"";
	const run = async (action: () => Promise<void>) => {
		setBusy(true);
		onBusyChange?.(true);
		setError(undefined);
		try {
			await action();
		} catch (cause) {
			if (
				(isProjectAccountsNotAllowed(cause) ||
					isProjectAccountsMoveWidens(cause)) &&
				prepared &&
				projectId
			) {
				if (!isMainWindow()) {
					setError({ message: t("agents.projectAccounts.mainWindowOnly") });
					return;
				}
				setOutsideConfirm({
					keptFor: keptForProjects(cause),
					kind: isProjectAccountsMoveWidens(cause) ? "widens" : "not_allowed",
					projectId,
				});
				return;
			}
			const failure = agentProjectMoveFailure(
				cause,
				plan ? "plan" : "prepare",
				target,
			);
			setError(failure);
			if (failure.startOver) {
				setPlan(undefined);
				setAttempted(false);
				setPrepared(undefined);
				setRepairAvailable(false);
			}
		} finally {
			setBusy(false);
			onBusyChange?.(false);
		}
	};
	const confirmOutsideMove = (replace = false) => {
		if (!outsideConfirm || !prepared || !prepared.agentId) return;
		const pending = outsideConfirm;
		void run(async () => {
			try {
				await runWithManualMoveOverride(
					prepared.backendProfileId ?? "local",
					prepared.agentId!,
					{ kind: "project", projectId: pending.projectId },
					async (override) => {
						const nextPlan =
							plan ?? (await prepared.preview(pending.projectId, override));
						setPlan(nextPlan);
						setAttempted(true);
						await prepared.apply(nextPlan, override);
					},
					{ replace },
				);
				finish();
			} catch (cause) {
				if (projectAccountsGoesByOtherApp(cause)) {
					setOutsideConfirm({ ...pending, otherApp: true });
					return;
				}
				setOutsideConfirm(undefined);
				throw cause;
			}
		});
	};
	// A move already attempted keeps its own next steps.
	const limited = !attempted && error?.limit === true;
	const toRun = attempted ? undefined : error?.commands;
	const moveProfileId = prepared?.backendProfileId;
	const otherAppServer =
		useServerName(
			moveProfileId && moveProfileId !== "local" ? moveProfileId : undefined,
		) ??
		moveProfileId ??
		"";
	return {
		busy,
		attempted,
		open,
		start: () => {
			setOpen(true);
			if (!attempted) {
				setPlan(undefined);
				setPrepared(undefined);
				setProjectId("");
				void run(prepare);
			}
		},
		dialog: (
			<Dialog
				open={open}
				onOpenChange={(value) => {
					if (!busy) setOpen(value);
				}}
			>
				<DialogContent>
					<DialogHeader>
						<DialogTitle>{t("agents.projectMove.title")}</DialogTitle>
						<DialogDescription>
							{t("agents.projectMove.description")}
						</DialogDescription>
					</DialogHeader>
					<SelectField
						aria-label={t("agents.projectMove.destination")}
						value={projectId}
						disabled={busy || attempted || !prepared}
						display={
							projects.find((p) => p.id === projectId)?.displayName ??
							t("agents.projectMove.destination")
						}
						onValueChange={(value) => {
							setProjectId(value);
							setPlan(undefined);
							setOutsideConfirm(undefined);
							// Another destination doesn't lift a limit.
							if (!limited) setError(undefined);
						}}
					>
						{projects.map((project) => (
							<SelectOption key={project.id} value={project.id}>
								{project.displayName}
							</SelectOption>
						))}
					</SelectField>
					{prepared && !prepared.complete && (
						<p className="text-xs text-muted-foreground">
							{t("agents.projectMove.partial")}
						</p>
					)}
					{plan && (
						<dl className="space-y-2 break-all text-sm">
							<dt className="text-muted-foreground">
								{t("agents.projectMove.source")}
							</dt>
							<dd>{plan.workspaceMove.sourceWorkspace.rootPath}</dd>
							<dt className="text-muted-foreground">
								{t("agents.projectMove.destination")}
							</dt>
							<dd>{plan.workspaceMove.targetWorkspace.rootPath}</dd>
						</dl>
					)}
					{attempted && plan && (
						<div className="flex gap-2">
							<Button
								variant="outline"
								size="sm"
								disabled={busy}
								onClick={() => {
									// A move still under way keeps saying what it waits on.
									const waiting = error?.underWay ? error : undefined;
									void run(async () => {
										const status = await prepared?.status(plan);
										setRepairAvailable(status === "repair_required");
										if (status === "not_changed") {
											setPlan(undefined);
											setAttempted(false);
											setPrepared(undefined);
										} else if (status === "completed") finish();
										else if (status === "under_way")
											setError(
												waiting ?? {
													message: t("agents.projectMove.underWay", {
														project: target,
														pending: t("agents.changeUnderWay.keepsTrying"),
													}),
													underWay: true,
												},
											);
										else setError({ message: "unconfirmed" });
									});
								}}
							>
								{t("agents.projectMove.status")}
							</Button>
							{repairAvailable && (
								<Button
									variant="outline"
									size="sm"
									disabled={busy}
									onClick={() =>
										void run(async () => {
											await prepared?.repair(plan);
											finish();
										})
									}
								>
									{t("agents.projectMove.repair")}
								</Button>
							)}
						</div>
					)}
					{/* A move the backend still drives waits, as a waiting account
					    switch does, and one Dure couldn't learn of may have gone
					    ahead: neither is an error (#2662), nor is a limit or a
					    session the person can end (#3893). */}
					{error && (error.underWay || attempted || limited || toRun) ? (
						<p role="status" className="text-xs text-status-warn">
							{error.underWay || limited || toRun
								? error.message
								: t("agents.projectMove.unconfirmed", { project: target })}
						</p>
					) : (
						error && <ErrorText>{error.message}</ErrorText>
					)}
					{toRun?.map((command) => (
						<CopyableCommand key={command} command={command} wrap />
					))}
					{outsideConfirm ? (() => {
						const otherAppQuestion = t("settings.projectAccounts.otherApp", {
							server: otherAppServer,
						});
						return (
							<InlineConfirmRow
								wholeQuestion
								confirmVariant="default"
								busy={busy}
								question={
									outsideConfirm.otherApp
										? otherAppQuestion
										: outsideConfirm.kind === "widens"
											? t("agents.projectAccounts.moveWidens", {
													target,
													current: prepared?.currentProjectName ?? "",
													agent:
														prepared?.agentName ?? prepared?.agentId ?? "",
												})
											: t(outsideConfirm.keptFor
													? "settings.accountKeep.move"
													: "agents.projectAccounts.moveNotAllowed", {
													projects: outsideConfirm.keptFor ?? "",
													account:
														prepared?.currentAccountLabel ??
														t("common.systemDefault"),
													target,
													agent:
														prepared?.agentName ?? prepared?.agentId ?? "",
												})
								}
								confirmLabel={
									outsideConfirm.otherApp
										? t("agents.projectAccounts.replaceAndMove")
										: t("agents.projectAccounts.moveButton", { target })
								}
								onCancel={() => setOutsideConfirm(undefined)}
								onConfirm={() =>
									confirmOutsideMove(outsideConfirm.otherApp === true)
								}
							>
								{outsideConfirm.otherApp ? (
									<KeepWhole text={otherAppQuestion} name={otherAppServer} />
								) : undefined}
							</InlineConfirmRow>
						);
					})() : (
						<DialogActionFooter
							busy={busy}
							disabled={
								repairAvailable ||
								(!!prepared && !projectId) ||
								error?.underWay === true ||
								limited
							}
							onCancel={() => setOpen(false)}
							confirmLabel={t(
								!prepared
									? "common.retry"
									: plan
										? "agents.projectMove.confirm"
										: "agents.projectMove.preview",
							)}
							onConfirm={() =>
								void run(async () => {
									if (!prepared) {
										await prepare();
										return;
									}
									if (!plan) {
										setPlan(await prepared.preview(projectId));
										return;
									}
									setAttempted(true);
									await prepared.apply(plan);
									finish();
								})
							}
						/>
					)}
				</DialogContent>
			</Dialog>
		),
	};
}

/** The pane's menu and the large window's button share the same dialog. */
export function AgentProjectMove({
	port,
	onBusyChange,
	menuId,
	...entry
}: AgentProjectMoveEntryOptions & AgentProjectMoveDialogOptions & { menuId?: string }) {
	const move = useAgentProjectMoveDialog({ port, onBusyChange });
	const refusal = useAgentProjectMoveRefusal(entry);
	useAgentMenuEntry(menuId, "move", menuId ? (
		<AgentProjectMoveItem {...entry} disabled={entry.disabled || move.busy} onMove={move.start} />
	) : null);
	if (menuId) return move.dialog;
	// A move already attempted keeps its own next steps.
	const reason = entry.disabled || !move.attempted ? refusal.reason : undefined;
	const ask = () => {
		if (!move.busy && !move.open && !move.attempted) void refusal.ask();
	};
	return (
		<>
			<Button
				variant="ghost"
				size="icon-xs"
				title={reason ?? t("agents.projectMove.title")}
				aria-label={t("agents.projectMove.title")}
				disabled={entry.disabled || move.busy || !!reason}
				onPointerEnter={ask}
				onFocus={ask}
				onClick={move.start}
			>
				<FolderInput className="size-3.5" />
			</Button>
			{move.dialog}
		</>
	);
}

/** A dropdown menu's entry; its dialog is the window's
 * (`AgentProjectMoveDialogHost`). It asks as the menu opens, and says why it
 * can't be chosen below its name: a menu entry has no tooltip. */
export function AgentProjectMoveItem(props: AgentProjectMoveEntryOptions & ({ agentId: string } | { onMove: () => void })) {
	const entry = props;
	const start = "onMove" in props ? props.onMove : () => openAgentProjectMove(props.agentId);
	const { disabled, reason, ask } = useAgentProjectMoveRefusal(entry);
	const first = useRef(ask);
	useEffect(() => void first.current(), []);
	return (
		<DropdownMenuItem
			disabled={disabled}
			// The dialog takes the focus after the closing menu gave it back.
			onSelect={() => window.setTimeout(start, 0)}
			className={reason ? "items-start data-disabled:opacity-100" : undefined}
		>
			<FolderInput className={reason ? "mt-0.5 opacity-50" : undefined} />
			{reason ? (
				<span className="min-w-0">
					<span className="block opacity-50">{t("agents.projectMove.title")}</span>
					<span className="block max-w-64 whitespace-normal text-muted-foreground">
						{reason}
					</span>
				</span>
			) : (
				t("agents.projectMove.title")
			)}
		</DropdownMenuItem>
	);
}

/** The dialog of a move started from a menu. It is the window's: what offered
 * the move can go while the move runs, as a Work column does when its agent
 * first writes. */
export function AgentProjectMoveDialogHost() {
	const { agentId, opening } = useAgentProjectMoveRequest();
	return agentId ? <RequestedMove key={opening} agentId={agentId} /> : null;
}

function RequestedMove({ agentId }: { agentId: string }) {
	const { start, dialog } = useAgentProjectMoveDialog({ port: localAgentProjectMovePort(agentId) });
	const first = useRef(start);
	useEffect(() => first.current(), []);
	return dialog;
}
