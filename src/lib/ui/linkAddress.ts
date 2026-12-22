// Where a link goes, on one line of a menu. The host says whose page it is, so
// it is always whole; what follows it gives way, in the middle.

/** About as many characters as a menu's line holds. */
const LINE = 52;
/** What is left of a long path beside a long host. */
const SHORTEST_PATH = 16;

export function linkAddress(address: string): string {
	if (!URL.canParse(address)) return address;
	// Read as the browser reads it: a name before an `@` isn't the host.
	const { protocol, host, pathname, search, hash } = new URL(address);
	const place = host ? `${protocol}//${host}` : `${protocol}${pathname}`;
	const path = `${host && pathname !== "/" ? pathname : ""}${search}${hash}`;
	const room = Math.max(LINE - place.length, SHORTEST_PATH);
	if (path.length <= room) return place + path;
	const end = Math.floor((room - 1) / 2);
	return `${place}${path.slice(0, room - 1 - end)}…${path.slice(-end)}`;
}

/** Whether `words` are the address itself, as it is or as a browser writes it
 * (`한국` for `%ED%95%9C%EA%B5%AD`). */
export function isAddressItself(words: string, address: string): boolean {
	if (words === address) return true;
	return URL.canParse(words) && URL.canParse(address) && new URL(words).href === new URL(address).href;
}
