/**
 * What Settings → Mobile says of a phone or a code that is being removed (#2247).
 */

import type { Removal } from "@/lib/ipc";

interface RemovalSentence {
	readonly id: string;
	/** The servers it names. */
	readonly servers?: readonly string[];
}

interface RemovalCopy {
	readonly sentences: readonly RemovalSentence[];
	/** Every server that may still let it in, as far as is known. */
	readonly servers: readonly string[];
	/** Whether there may be others. */
	readonly more: boolean;
	/** What the servers said, or the connection to them. None before they were
	 *  asked. */
	readonly details: string | undefined;
	/** Whether something went wrong, and it is not only under way. */
	readonly attention: boolean;
	/** Whether asking again can change anything. */
	readonly retry: boolean;
	/** Whether the person may stop it. Not before it is saved: until then the
	 *  tries are what keeps the phone out. */
	readonly stop: boolean;
}

export function removalCopy({
	label,
	cut,
	left,
	unsure,
	saved,
	connections = [],
	taken = [],
}: Removal): RemovalCopy {
	const of = label === null ? "code" : "phone";
	const names = (gone: boolean) =>
		left.filter((server) => server.gone === gone).map((server) => server.name);
	const tried = names(false);
	const gone = names(true);
	const asked = left.length > 0 || unsure !== null;
	const unchecked = connections.length > 0;
	const news = unchecked || taken.length > 0;
	const sentences: RemovalSentence[] = [];
	const state = !cut
		? "notYet"
		: tried.length > 0
			? "left"
			: unsure !== null
				? "unsure"
				: asked || news || !saved || label === null
					? "here"
					: "asking";
	sentences.push({ id: `settings.mobile.removals.${of}.${state}`, servers: tried });
	if (unchecked)
		sentences.push({ id: "settings.mobile.removals.connections", servers: connections });
	if (taken.length > 0) sentences.push({ id: "settings.mobile.removals.taken", servers: taken });
	if (gone.length > 0)
		sentences.push({ id: "settings.mobile.removals.gone", servers: gone });
	if (tried.length > 0 && unsure !== null)
		sentences.push({ id: "settings.mobile.removals.unsureToo" });
	if (!saved) sentences.push({ id: "settings.mobile.removals.unsaved" });
	return {
		sentences,
		servers: [...tried, ...gone],
		more: unsure !== null,
		details: asked
			? [...left.map(({ name, failure }) => `${name}: ${failure}`), ...(unsure ? [unsure] : [])].join(
					"\n",
				)
			: undefined,
		attention: state !== "asking",
		retry: tried.length > 0 || unsure !== null,
		stop: (asked || news) && cut && saved,
	};
}
