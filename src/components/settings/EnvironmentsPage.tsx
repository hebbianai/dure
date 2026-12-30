import { useState } from "react";
import { WorktreeAgentDialog } from "@/components/agents/WorktreeAgentDialog";
import { SectionTitle } from "@/components/settings/SettingsSection";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import {
	connectWorkspaceEnvironment,
	WorkspaceEnvironmentConnectError,
} from "@/lib/environments/connectWorkspaceEnvironment";
import { useWorkspaceEnvironments } from "@/lib/environments/useWorkspaceEnvironments";
import {
	type EnvironmentOperation,
	environmentActions,
	type WorkspaceEnvironment,
} from "@/lib/environments/workspaceEnvironmentContract";
import { t } from "@/lib/i18n";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { transitionEnvironment } from "@/lib/ipc/dureWorkspaceEnvironment";
import { errorMessage } from "@/lib/payloadGuards";
import type { Project } from "@/types";
import { useEnvironmentsPageState } from "./useEnvironmentsPageState";

export function EnvironmentsPage({ onClose }: { onClose: () => void }) {
	const { desktopId } = useEnvironmentsPageState();
	const { snapshot, error: loadError, refresh } = useWorkspaceEnvironments();
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [connectFailure, setConnectFailure] = useState<{
		id: string;
		message: string;
		hostId?: string;
	} | null>(null);
	const [confirm, setConfirm] = useState<{
		environment: WorkspaceEnvironment;
		operation: EnvironmentOperation;
	} | null>(null);
	const [project, setProject] = useState<Project | null>(null);
	const perform = async (
		environment: WorkspaceEnvironment,
		operation: EnvironmentOperation,
	) => {
		if (!snapshot) return;
		setBusy(true);
		setError(undefined);
		try {
			await transitionEnvironment(environment, operation, snapshot.authority);
			setConfirm(null);
		} catch (cause) {
			setError(
				dureBackendRefused(cause, "environment_git_for_windows_missing")
					? t("common.gitForWindowsMissing")
					: t("environments.failed"),
			);
		} finally {
			await refresh().catch(() => {});
			setBusy(false);
		}
	};
	const connect = async (environment: WorkspaceEnvironment) => {
		setBusy(true);
		setConnectFailure(null);
		try {
			setProject(await connectWorkspaceEnvironment(environment));
		} catch (cause) {
			setConnectFailure({
				id: environment.id,
				message: errorMessage(cause),
				hostId:
					cause instanceof WorkspaceEnvironmentConnectError
						? cause.hostId
						: undefined,
			});
		} finally {
			setBusy(false);
		}
	};
	return (
		<>
			<SectionTitle
				title={t("environments.title")}
				desc={t("environments.description")}
			/>
			<div>
				<Button
					type="button"
					variant="glass"
					size="sm"
					disabled={busy}
					onClick={() => void refresh().catch(() => {})}
				>
					{t("common.refresh")}
				</Button>
			</div>
			{(error || Boolean(loadError)) && (
				<ErrorText>{error ?? t("environments.failed")}</ErrorText>
			)}
			{snapshot?.environments.length === 0 && (
				<p className="text-sm text-muted-foreground">
					{t("environments.empty")}
				</p>
			)}
			<div className="flex flex-col divide-y divide-border">
				{snapshot?.environments.map((environment) => {
					const actions = environmentActions(
						environment,
						snapshot.resumeAvailable,
					);
					return (
						<section key={environment.id} className="flex flex-col gap-2 py-4">
							<div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
								<span className="text-sm font-medium">{environment.name}</span>
								<span className="text-xs text-muted-foreground" role="status">
									{t(`environments.status.${environment.status}`)}
								</span>
								{environment.status === "suspended" &&
									actions.includes("resume") && (
										<p className="w-full text-end text-xs text-muted-foreground">
											{t("environments.resumeCost")}
										</p>
									)}
							</div>
							<p
								className="truncate text-xs text-muted-foreground"
								title={environment.projectPath}
							>
								{environment.recipeName} · {environment.projectPath}
							</p>
							{environment.error && (
								<ErrorText>
									{t("environments.providerFailed")}{" "}
									<code>{environment.error}</code>
								</ErrorText>
							)}
							{connectFailure?.id === environment.id && (
								<SshFailure
									error={connectFailure.message}
									hostId={connectFailure.hostId}
									onRetry={() => void connect(environment)}
									busy={busy}
									leaveDialog={onClose}
									className="max-w-none"
								>
									<ErrorText>{t("environments.failed")}</ErrorText>
								</SshFailure>
							)}
							{confirm?.environment.id === environment.id ? (
								<InlineConfirmRow
									question={t(
										confirm.operation === "destroy"
											? "environments.destroyConfirm"
											: "environments.suspendConfirm",
									)}
									confirmLabel={t(`environments.${confirm.operation}`)}
									busy={busy}
									onCancel={() => setConfirm(null)}
									onConfirm={() =>
										void perform(confirm.environment, confirm.operation)
									}
								/>
							) : (
								<div className="flex flex-wrap gap-2">
									{environment.status === "running" && (
										<Button
											type="button"
											size="sm"
											variant="glass"
											disabled={busy}
											onClick={() => void connect(environment)}
										>
											{t("environments.open")}
										</Button>
									)}
									{actions.map((operation) => (
										<Button
											key={operation}
											data-setting={t(`environments.${operation}`)}
											type="button"
											size="sm"
											variant={
												operation === "destroy" ? "destructive" : "ghost"
											}
											disabled={busy}
											onClick={() =>
												operation === "resume"
													? void perform(environment, operation)
													: setConfirm({ environment, operation })
											}
										>
											{t(`environments.${operation}`)}
										</Button>
									))}
								</div>
							)}
						</section>
					);
				})}
			</div>
			{project?.sshHostId && desktopId && (
				<WorktreeAgentDialog
					desktopId={desktopId}
					host={{ id: project.sshHostId, name: project.name }}
					initialPath={project.path}
					onClose={() => setProject(null)}
				/>
			)}
		</>
	);
}
