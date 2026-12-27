import { t } from "@/lib/i18n";
import type { SshHostConfig } from "@/types";

/** Which copy of a repository a menu acts on: its computer, then its folder,
 * as one computer can hold two. */
export function RepositoryPlaceLabel({
	hostId,
	path,
	sshHosts,
}: {
	hostId?: string;
	path: string;
	sshHosts: readonly SshHostConfig[];
}) {
	return (
		<span className="min-w-0 text-xs">
			<span className="block break-words">
				{hostId
					? (sshHosts.find(({ id }) => id === hostId)?.name ??
						t("common.sshHostNotFound"))
					: t("common.backend.thisComputer")}
			</span>
			<span className="block break-all font-mono text-meta text-muted-foreground">
				{path}
			</span>
		</span>
	);
}
