import { useRef, useState } from "react";
import { GitBranch, Info, Pin, Trash2 } from "lucide-react";
import { WorktreeAgentDialog } from "@/components/agents/WorktreeAgentDialog";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { openGitPanel } from "@/lib/workspace/dock/openScmPanel";
import type { Project, SshHostConfig } from "@/types";
import { ProjectInfoDialog } from "./ProjectInfoDialog";
import { SpacesRepositoryActions } from "./SpacesRepositoryActions";
import {
	useRepositoryQuickAdd,
	type RepositoryAddAgentDialogTarget,
} from "./useRepositoryQuickAdd";

export function LocationActions({
	project,
	sshHosts,
	activeSpaceId,
	pinned,
	onPin,
	onRemove,
	onLaunch,
}: {
	project: Project;
	sshHosts: readonly SshHostConfig[];
	activeSpaceId: string;
	pinned: boolean;
	onPin(): void;
	onRemove(): void;
	onLaunch(): void;
}) {
	const infoButton = useRef<HTMLButtonElement>(null);
	const [info, setInfo] = useState(false);
	const [options, setOptions] = useState<RepositoryAddAgentDialogTarget | null>(
		null,
	);
	const {
		onAddRepositoryTerminal,
		onAddRepositoryAgent,
		onAddRepositoryAgentWithOptions,
	} = useRepositoryQuickAdd(setOptions);
	const hostId = project.kind === "ssh" ? project.sshHostId : undefined;
	const available =
		project.kind !== "ssh" || sshHosts.some((host) => host.id === hostId);
	return (
		<>
			{available && (
				<SpacesRepositoryActions
					targets={[
						{
							label: project.name,
							projectId: project.id,
							path: project.path,
							hostId,
						},
					]}
					sshHosts={sshHosts}
					onAddTerminal={(target) => {
						onAddRepositoryTerminal(activeSpaceId, target);
						onLaunch();
					}}
					onAddAgent={(target, provider) =>
						onAddRepositoryAgent(activeSpaceId, target, provider)
					}
					onAddAgentWithOptions={(target) =>
						onAddRepositoryAgentWithOptions(activeSpaceId, target)
					}
				/>
			)}
			<span className="flex shrink-0 items-center gap-1 opacity-0 transition-opacity [.group:focus-within_:where(&)]:opacity-100 group-hover:opacity-100">
				<IconButton
					ref={infoButton}
					title={t("spaces.projectInfo.title")}
					onClick={() => setInfo(true)}
				>
					<Info />
				</IconButton>
				{project.isRepo && (
					<IconButton
						title={t("common.sourceControl")}
						onClick={() => openGitPanel(activeSpaceId, project)}
					>
						<GitBranch />
					</IconButton>
				)}
				<IconButton
					title={
						pinned
							? t("spaces.locations.unpin")
							: t("spaces.locations.pinToTop")
					}
					className={cn(pinned && "text-status-warn")}
					onClick={onPin}
				>
					<Pin className={cn(pinned && "fill-current")} />
				</IconButton>
				<IconButton
					title={t("spaces.locations.remove")}
					className="hover:text-destructive"
					onClick={onRemove}
				>
					<Trash2 />
				</IconButton>
			</span>
			{info && (
				<ProjectInfoDialog
					project={project}
					sshHosts={sshHosts}
					onOpenChange={setInfo}
					onCloseAutoFocus={(event) => {
						event.preventDefault();
						infoButton.current?.focus();
					}}
				/>
			)}
			{options && (
				<WorktreeAgentDialog {...options} onClose={() => setOptions(null)} />
			)}
		</>
	);
}
