import { pathLastFolders } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import { type ProjectPathRecord, projectIndexFor } from "@/lib/spaces/projectIndex";

interface NamedProject extends ProjectPathRecord {
	readonly name: string;
}

/** What a heading says after the name of `projectId`'s repository while
 * another repository has the same name: its owner, or without a repository
 * key its server or its folder on this computer. Two that would still read
 * alike say it in full. */
export function repositoryNameHint(
	projectId: string | undefined,
	projects: readonly NamedProject[],
	sshHosts: readonly { readonly id: string; readonly name: string }[],
): string | undefined {
	const index = projectIndexFor(projects);
	const project = index.byId.get(index.repositoryId(projectId ?? ""));
	if (!project) return undefined;
	const hintsOf = ({ path, repositoryKey, sshHostId }: NamedProject) => {
		if (repositoryKey) {
			const [host, ...names] = repositoryKey.split("/");
			return {
				short: names.slice(0, -1).join("/") || host,
				full: repositoryKey,
			};
		}
		if (!sshHostId) return { short: pathLastFolders(path), full: path };
		const server =
			sshHosts.find(({ id }) => id === sshHostId)?.name ?? t("common.remote");
		return { short: server, full: `${server} · ${path}` };
	};
	const namesakes = projects.filter(
		({ id, name }) =>
			name === project.name &&
			id !== project.id &&
			index.repositoryId(id) === id,
	);
	if (namesakes.length === 0) return undefined;
	const { short, full } = hintsOf(project);
	return namesakes.some((other) => hintsOf(other).short === short)
		? full
		: short;
}
