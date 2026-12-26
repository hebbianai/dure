export type SpacesEmptyStateKind = "no_match" | "no_locations" | "no_sessions";

export function spacesEmptyStateKind({
	query,
	hasLocations,
}: {
	query: string;
	hasLocations: boolean;
}): SpacesEmptyStateKind {
	if (query) return "no_match";
	return hasLocations ? "no_sessions" : "no_locations";
}
