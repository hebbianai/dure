import { forgetKeptOfProject } from "@/lib/ipc/keptValues";
import { useStore } from "@/store";
import type { Project } from "@/types";

/** Forgets the passwords and keys kept for `removed` (#4625), unless another
 * local project shares them, and says whether any may be left. The project is
 * gone from Dure by then, so that is no failed removal: Settings lists them. */
export async function forgetKeptOfRemovedProject(removed: Project): Promise<boolean> {
	if (removed.kind !== "local") return false;
	const stay = useStore.getState().projects.filter(({ id, kind }) => id !== removed.id && kind === "local");
	const forgotten = await forgetKeptOfProject(removed.path, stay.map(({ path }) => path));
	return !forgotten.taken || forgotten.left > 0;
}
