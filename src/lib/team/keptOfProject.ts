import { countKeptOfProject, forgetKeptOfProject } from "@/lib/ipc/keptValues";
import { useStore } from "@/store";
import type { Project } from "@/types";

const othersThan = (project: Project) =>
	useStore.getState().projects.filter(({ id, kind }) => id !== project.id && kind === "local").map(({ path }) => path);

/** How many passwords and keys go with `project` (#4625). */
export const keptOfProject = async (project: Project | undefined): Promise<number> =>
	project?.kind === "local" ? countKeptOfProject(project.path, othersThan(project)) : 0;

/** Forgets them. One the keystore would not remove stays in Settings, with
 * Try again: the project is gone from Dure by then. */
export async function forgetKeptOfRemovedProject(removed: Project): Promise<void> {
	if (removed.kind === "local") await forgetKeptOfProject(removed.path, othersThan(removed));
}
