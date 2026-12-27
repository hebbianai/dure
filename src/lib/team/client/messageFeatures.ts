// What this app reads of a message beyond what every backend sends. A backend
// sends such a field only to a client that names its feature, and one that
// does not list the feature refuses a request that names it (#4573).

/** A message can be a newer version of an earlier one. */
const MESSAGE_FEATURES = ["messages.replace.v1"];

/** The features a request names, of those a backend lists as `offered`. */
export function messageFeatures(offered: unknown): { reads?: readonly string[] } {
	const reads = Array.isArray(offered) ? MESSAGE_FEATURES.filter((feature) => offered.includes(feature)) : [];
	return reads.length ? { reads } : {};
}
