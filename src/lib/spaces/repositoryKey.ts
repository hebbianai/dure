// What makes copies of a repository on different computers the same one: the
// host and path of its `origin`, and nothing else of the address. The key is
// all Dure keeps and shows, so an address's user name, password or token
// never reaches a project record.

/** Hosts that read a repository's path without regard to case. */
const CASE_INSENSITIVE_PATH_HOSTS: ReadonlySet<string> = new Set(["github.com"]);

const URL_ADDRESS = /^([a-z][a-z0-9+.-]*):\/\/([^/]*)\/(.*)$/i;
/** `[user@]host:path`. A single letter before the colon is a Windows drive. */
const SCP_ADDRESS = /^([^/\\:]{2,}):(.*)$/;
const HOST = /^(?:[a-z0-9._-]+|\[[0-9a-f:.]+\])$/;

/** The authority's host: no user information, which ends at the last `@`,
 * and no port. */
function hostOf(authority: string): string {
	return authority
		.slice(authority.lastIndexOf("@") + 1)
		.replace(/:\d*$/, "")
		.toLowerCase();
}

function addressParts(
	address: string,
): { readonly authority: string; readonly path: string } | undefined {
	const url = URL_ADDRESS.exec(address);
	if (url) {
		return url[1].toLowerCase() === "file"
			? undefined
			: { authority: url[2], path: url[3] };
	}
	if (address.includes("://")) return undefined;
	const scp = SCP_ADDRESS.exec(address);
	return scp ? { authority: scp[1], path: scp[2] } : undefined;
}

/** `host/owner/name` for an origin that names a repository on a host. None
 * for a folder, a command, a malformed address or one of several lines: such
 * a project is never taken for another's copy. An `@` left in the path means
 * the user information was cut in the wrong place, so part of a password
 * could still be in it. */
export function repositoryKeyFromOrigin(origin: string): string | undefined {
	const address = origin.trim();
	if (!address || /[\0\s]/.test(address)) return undefined;
	const parts = addressParts(address);
	if (!parts) return undefined;
	const host = hostOf(parts.authority);
	const path = parts.path
		.replace(/[?#].*$/, "")
		.replace(/^\/+|\/+$/g, "")
		.replace(/\.git$/i, "");
	if (!HOST.test(host) || !path || /^:|@/.test(path)) return undefined;
	return `${host}/${CASE_INSENSITIVE_PATH_HOSTS.has(host) ? path.toLowerCase() : path}`;
}
