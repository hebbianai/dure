import type { SpacesFacetBucket } from "@/lib/spaces/spacesViewProjection";
import type {
	SpacesEnvironment,
	SpacesStatusFilter,
} from "@/lib/spaces/spacesViewOptions";
import { spacesStatusLabelKey } from "@/lib/spaces/spacesViewOptions";
import { t } from "./i18n";

export function environmentLabel(value: SpacesEnvironment): string {
	return t(
		value === "local"
			? "spaces.pane.environmentLocal"
			: value === "ssh"
				? "spaces.pane.environmentSsh"
				: "common.unknown",
	);
}

function statusLabel(value: SpacesStatusFilter): string {
	return t(spacesStatusLabelKey(value));
}

export function facetLabel(bucket: SpacesFacetBucket): string {
	if (bucket.axis === "location") return bucket.label ?? t("common.unknown");
	if (bucket.axis === "environment") return environmentLabel(bucket.value);
	if (bucket.axis === "status") return statusLabel(bucket.value);
	const keys = {
		today: "spaces.group.updatedToday",
		yesterday: "spaces.group.updatedYesterday",
		lastSevenDays: "spaces.group.updatedLastSevenDays",
		older: "spaces.group.updatedOlder",
		unknown: "common.unknown",
	};
	return t(keys[bucket.value]);
}
