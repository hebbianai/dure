import { inspectLocalDirectory } from "@/lib/ipc";
import { foldersAbove } from "@/lib/files/paths";

/** `path`, or its nearest parent that is still a folder on this machine.
 * Undefined when only the filesystem root is left: that says nothing about
 * where `path` was. */
export async function nearestExistingFolder(
	path: string,
): Promise<string | undefined> {
	for (const folder of [path, ...foldersAbove(path)]) {
		const exists = await inspectLocalDirectory(folder).then(
			() => true,
			() => false,
		);
		if (exists) return folder;
	}
	return undefined;
}
