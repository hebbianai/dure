import { nearestExistingFolder } from "@/lib/files/existingFolder";
import { homeDir } from "@/lib/ipc";

/** Where a shell that replaces a pane's shell opens: the folder the shell was
 * in (`shellPaneWorkingDirectory.ts`), else the one the pane opened it in, else
 * home. A folder can be gone (a removed worktree, /tmp after a boot), and a
 * shell can't start in one, so each is taken at its nearest existing parent. */
export async function shellReplacementFolder(
	params: Record<string, unknown>,
	liveCwd: string | undefined,
): Promise<string> {
	for (const folder of [params.cwd || liveCwd, params.launchCwd]) {
		if (typeof folder !== "string" || !folder) continue;
		const existing = await nearestExistingFolder(folder);
		if (existing) return existing;
	}
	return homeDir();
}

/** A short, stable digest of a replacement's identity. Hmux binds a Session to
 * its first create request for good, so whatever changes the request (the
 * folder above) belongs in the identity, and a retry asks for the same one. */
export async function shellReplacementDigest(
	parts: readonly string[],
): Promise<string> {
	const encoded = new TextEncoder().encode(parts.join("\0"));
	const bytes = new Uint8Array(
		await globalThis.crypto.subtle.digest("SHA-256", encoded),
	);
	return [...bytes]
		.slice(0, 16)
		.map((value) => value.toString(16).padStart(2, "0"))
		.join("");
}
