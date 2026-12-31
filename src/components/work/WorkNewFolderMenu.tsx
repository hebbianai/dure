import { ChevronDown, Folder } from "lucide-react";
import { ProjectRepositoryNotice } from "@/components/agents/ProjectRepositoryNotice";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { agentsWorkingIn, checkoutLine, withCheckout } from "@/lib/work/newAgentCheckout";
import { readWorkRowName } from "@/lib/work/workRows";
import type { useWorkNew } from "./useWorkNew";
import { WorkNewPlaceMenu } from "./WorkNewPlaceMenu";

export function WorkNewFolderMenu({ state, disabled, onFolder }: {
	state: ReturnType<typeof useWorkNew>;
	disabled: boolean;
	onFolder(): void;
}) {
	const place = !state.choices.cloud && state.isRepo && state.checkout && checkoutLine(state.checkout);
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild>
				<button
					type="button"
					disabled={disabled}
					className="flex min-w-0 items-center wrap-anywhere gap-1 rounded-md px-1 py-1 hover:bg-glass-tint-hover"
				>
					<Folder aria-hidden="true" className="size-3.5" />
					{state.choices.folderPath ?? state.project?.name ?? t("work.new.noProject")}
					{place && <> · {place}</>}
					<ChevronDown aria-hidden="true" className="size-3" />
				</button>
			</DropdownMenuTrigger>
			<DropdownMenuContent align="start" className="w-80">
				<DropdownMenuItem
					onSelect={() =>
						state.change({ projectId: null, folderPath: undefined })
					}
				>
					{t("work.new.noProject")}
				</DropdownMenuItem>
				<DropdownMenuSeparator />
				{state.projects.map((project) => (
					<DropdownMenuItem
						key={project.id}
						onSelect={() =>
							state.change({
								projectId: project.id,
								folderPath: undefined,
								hostId: project.sshHostId ?? null,
							})
						}
					>
						<span className="flex min-w-0 flex-col">
							<span>{project.name}</span>
							<span className="truncate text-meta text-muted-foreground">
								{project.path} ·{" "}
								{state.hosts.find(
									(host) => host.id === project.sshHostId,
								)?.name ?? t("common.backend.thisComputer")}
							</span>
						</span>
					</DropdownMenuItem>
				))}
				<DropdownMenuSeparator />
				{state.folder && !state.choices.cloud && (
					<>
						<ProjectRepositoryNotice {...state.repository} />
						{state.isRepo && <WorkNewPlaceMenu
							folder={state.folder}
							hosts={state.hosts}
							checkout={state.checkout}
							agentsIn={(path) => agentsWorkingIn(path, state.conversations.rows, state.profile).map(readWorkRowName)}
							onChange={(checkout) => state.change(withCheckout(state.choices, checkout))}
						/>}
					</>
				)}
				<DropdownMenuItem onSelect={() => onFolder()}>
					{t("work.new.chooseFolder")}
				</DropdownMenuItem>
			</DropdownMenuContent>
		</DropdownMenu>
	);
}
