import type { Project } from "@/types";

/** Where a repository checkout is: its root folder, on this machine or on an
 *  SSH host. The source-control surfaces reach a repository by its location,
 *  whether or not a project registered it. */
export interface RepositoryLocation {
	path: string;
	kind: Project["kind"];
	sshHostId?: string;
	/** Defaults to the folder's name. */
	name?: string;
}
