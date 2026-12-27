import { type ReactNode, useId } from "react";
import {
	SpacesRepositoryHeader,
} from "@/components/spaces/SpacesRepositoryHeader";
import {
	FOLD_REVEAL_CLASS,
	useFoldMotion,
} from "@/components/spaces/useFoldMotion";
import type {
	RepositorySpaceRow,
	SpaceRepositoryGroup,
} from "@/lib/spaces/spaceRepositoryGroups";
import type { Project, SshHostConfig } from "@/types";

interface SpacesRepositoryFoldBaseProps {
	group: SpaceRepositoryGroup<RepositorySpaceRow & { readonly cwd?: string }>;
	foldKey: string;
	labelledBy: string;
	projects: readonly Project[];
	sshHosts: readonly SshHostConfig[];
	children: ReactNode;
}

export function SpacesRepositoryFold({
	group,
	foldKey,
	labelledBy,
	projects,
	sshHosts,
	children,
}: SpacesRepositoryFoldBaseProps) {
	const headingId = useId();
	const { sectionRef, collapsed, onToggle } = useFoldMotion(foldKey);
	return (
		// The fold lands instantly and animates on the compositor (useFoldMotion):
		// what appears fades in, what follows glides. An open group ends with an
		// 8px breath so the next head row does not sit on its last row; the
		// breath folds with the rows.
		<section
			ref={sectionRef}
			aria-labelledby={[labelledBy, headingId].join(" ")}
			data-space-repository-group={group.key}
			className={collapsed ? "pb-2" : "pb-5 last:pb-2"}
		>
			<SpacesRepositoryHeader
				group={group}
				headingId={headingId}
				collapsed={collapsed}
				onToggleCollapsed={onToggle}
				projects={projects}
				sshHosts={sshHosts}
			/>
			{!collapsed && <div className={FOLD_REVEAL_CLASS}>{children}</div>}
		</section>
	);
}
