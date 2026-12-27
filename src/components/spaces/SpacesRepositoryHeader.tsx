// The unopened queue keeps its folder toggles. Project actions live in Manage projects.
import { Folder, FolderOpen } from "lucide-react";
import { memo } from "react";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { Titled } from "@/components/ui/tooltip";
import { Badge } from "@/components/ui/badge";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { OverflowRevealText } from "@/components/ui/overflow-reveal-text";
import { repositoryNameHint } from "@/lib/spaces/repositoryNameHint";
import {
	type SpaceRepositoryGroup as RepositoryGroup,
	type RepositorySpaceRow,
	repositoryRemoteHostId,
} from "@/lib/spaces/spaceRepositoryGroups";
import { cn } from "@/lib/utils";
import type { Project, SshHostConfig } from "@/types";

interface SpacesRepositoryHeaderBaseProps {
	group: RepositoryGroup<RepositorySpaceRow & { readonly cwd?: string }>;
	/** Heading element id — the enclosing section labels itself with it. */
	headingId: string;
	collapsed: boolean;
	onToggleCollapsed: () => void;
	/** Remote determination reads the project record, so the registry rides
	 *  along instead of a pre-resolved flag. */
	projects: readonly Project[];
	sshHosts: readonly SshHostConfig[];
}

export const SpacesRepositoryHeader = memo(function SpacesRepositoryHeader({
	group,
	headingId,
	collapsed,
	onToggleCollapsed,
	projects,
	sshHosts,
}: SpacesRepositoryHeaderBaseProps) {
	const remoteHostId = repositoryRemoteHostId(group, projects);
	const remoteHostLabel = remoteHostId
		? sshHosts.find((host) => host.id === remoteHostId)?.name
		: undefined;
	const hint = repositoryNameHint(group.projectId, projects, sshHosts);
	const headingName = hint ? `${group.label} · ${hint}` : group.label;
	const FolderGlyph = collapsed ? Folder : FolderOpen;
	const headingContent = (
		<>
			<FolderGlyph
				aria-hidden="true"
				className="size-3.5 shrink-0 text-sidebar-foreground/70"
			/>
			<span
				// 13px at either level. Size says what a row *is*, not how deep it
				// sits: the grouping flips between space-first and project-first
				// from the view menu, and with size bound to depth the same
				// repository jumped between 13px and 11px on a reorder — the list
				// looked like it had re-ranked its contents when only the nesting
				// changed. Both comps agree (3419:88033 and 3427:87274 nest the
				// two the opposite way and draw the folder at 13px in each).
				className={cn(
					// −16px for the fading viewport's own trailing padding, so what
					// follows sits 8px from the text rather than 24 (see
					// SpacesGroupHeader).
					!hint && "-mr-4",
					"min-w-0 text-xs font-medium leading-[18px]",
					sidebarSectionLabelTone(),
				)}
			>
				{/* Clipped the same way the rows below are: a fade, opening on
				    hover (SpacesGroupHeader carries the same note). */}
				<OverflowRevealText inline={Boolean(hint)} text={group.label} />
			</span>
			{hint && (
				// The name gives way first: the hint tells this heading from the
				// other one with the name.
				<OverflowRevealText
					inline
					text={`· ${hint}`}
					className="-ml-0.5 max-w-[50cqw] shrink-0 text-xs leading-[18px] text-muted-foreground"
				/>
			)}
		</>
	);
	return (
		<div className="group/label flex h-8 min-w-0 items-center gap-2 pr-1 pl-2">
			<h4
				id={headingId}
				aria-label={headingName}
				className="flex h-full min-w-0 flex-1 items-center"
			>
				<Titled title={headingName}>
					<button
						type="button"
						aria-label={headingName}
						aria-describedby={`${headingId}-details`}
						aria-expanded={!collapsed}
						className="flex h-full min-w-0 flex-1 items-center gap-2 rounded-sm text-left focus-visible:inset-ring-1 focus-visible:inset-ring-ring focus-visible:outline-none"
						onClick={onToggleCollapsed}
					>
						<span className="flex min-w-0 items-center gap-1.5">
							{headingContent}
						</span>
						<span
							id={`${headingId}-details`}
							className="flex min-w-0 flex-1 items-center gap-2"
						>
							{Boolean(remoteHostId) && (
								<Titled title={remoteHostLabel}>
									<Badge
										variant="outline"
										// py-0: Badge 기본값 py-0.5 + border를 h-[18px] 안에 그대로
										// 두면 내용 상자가 12px인데 줄 상자는 18px이라
										// overflow-hidden에 위아래가 3px씩 물린다.
										className="h-[18px] shrink-0 rounded-md px-2 py-0 text-[10px] leading-[18px] opacity-70"
									>
										SSH
									</Badge>
								</Titled>
							)}
							<DisclosureChevron hint open={!collapsed} />
						</span>
					</button>
				</Titled>
			</h4>
		</div>
	);
});
