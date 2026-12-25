import { FolderInput } from "lucide-react";
import { useRef, useState } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { agentProjectMoveFailure } from "@/lib/agents/agentProjectMoveFailure";
import type {
	AgentProjectMovePort,
	PreparedAgentProjectMove,
} from "@/lib/agents/agentProjectMoveTypes";
import { t } from "@/lib/i18n";
import type { AgentProjectMovePlan } from "@/lib/ipc/dureAgentProjectMove";

/** The move dialog. Its surface decides where the move runs through `port`. */
export function AgentProjectMove({
	port,
	disabled,
	disabledTitle,
	readRefusal,
	onBusyChange,
}: {
	port: AgentProjectMovePort;
	disabled?: boolean;
	/** Shown instead of the title while `disabled`, when the caller says why. */
	disabledTitle?: string;
	/** Reads why no move of this Agent can work now, by the move contract's
	 * code. Asked as the pointer or focus reaches the entry, which it then
	 * disables with that reason (#3893). */
	readRefusal?(): Promise<string | null>;
	onBusyChange?(busy: boolean): void;
}) {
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
	const [refused, setRefused] = useState<string>();
	const asked = useRef(0);
	const askRefusal = async () => {
		if (!readRefusal || disabled || busy || open || attempted) return;
		const ask = ++asked.current;
		const code = await readRefusal();
		if (ask === asked.current)
			setRefused(code ? agentProjectMoveFailure({ code }).message : undefined);
	};
	const finish = () => {
		setOpen(false);
		setPrepared(undefined);
		setPlan(undefined);
		setProjectId("");
		setAttempted(false);
		setRepairAvailable(false);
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
	const reason = attempted ? undefined : refused;
	// A move already attempted keeps its own next steps.
	const limited = !attempted && error?.limit === true;
	const toRun = attempted ? undefined : error?.commands;
	return (
		<>
			{/* A refused entry stays focusable, so the keyboard reaches its
			    reason too and asks again. */}
			<Button
				variant="ghost"
				size="icon-xs"
				className="aria-disabled:opacity-50 aria-disabled:hover:bg-transparent dark:aria-disabled:hover:bg-transparent"
				title={
					(disabled ? disabledTitle : reason) ?? t("agents.projectMove.title")
				}
				aria-label={t("agents.projectMove.title")}
				aria-disabled={reason ? true : undefined}
				disabled={disabled || busy}
				onPointerEnter={() => void askRefusal()}
				onFocus={() => void askRefusal()}
				onClick={() => {
					if (reason) return;
					setOpen(true);
					if (!attempted) {
						setPlan(undefined);
						setPrepared(undefined);
						setProjectId("");
						void run(prepare);
					}
				}}
			>
				<FolderInput className="size-3.5" />
			</Button>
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
				</DialogContent>
			</Dialog>
		</>
	);
}
