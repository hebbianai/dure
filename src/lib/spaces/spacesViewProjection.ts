import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPersonReason } from "@/lib/agents/needsPerson";
import { spaceRepositoryGroupKey } from "@/lib/spaces/spaceRepositoryGroups";
type SpacesEnvironment = "local" | "ssh" | "unknown";
type SpacesSource = `provider:${string}` | "shell" | "ssh";

export interface SpacesFacetSource {
	readonly activityAt?: number;
	readonly displayState?: AgentDisplayState;
	/** Why a person is needed, from the needs-person authority. */
	readonly needsPerson?: NeedsPersonReason;
	readonly programStatusKind?: string;
	readonly projectId?: string;
	readonly repositoryId?: string;
	readonly projectName?: string;
	readonly cwd?: string;
	readonly desktopId?: string;
	readonly desktopName?: string;
	readonly kind?: "agent" | "term" | "ssh";
	readonly hostId?: string;
	readonly hostLabel?: string;
	/** The server to name whatever the chosen fields: the repository over the
	 * row has copies on other computers. */
	readonly computer?: string;
	readonly provider?: string | null;
	readonly branch?: string;
}

interface SpacesFacetOption {
	readonly value: string;
	readonly label?: string;
}

export interface SpacesRowFacets {
	readonly updatedAt?: number;
	readonly status: AgentDisplayState;
	readonly environment: SpacesEnvironment;
	readonly repository: SpacesFacetOption;
	readonly location: SpacesFacetOption;
	readonly space: SpacesFacetOption;
	readonly machine: SpacesFacetOption;
	readonly source: SpacesSource;
	readonly branch?: string;
}

const UNKNOWN_VALUE = "unknown";

/** Stable session coordinates consumed by the phone's home projection. */
export function spacesRowFacets(row: SpacesFacetSource): SpacesRowFacets {
	const environment: SpacesEnvironment =
		row.kind === "ssh" || row.hostId
			? "ssh"
			: row.kind === "agent" || row.kind === "term"
				? "local"
				: "unknown";
	const repository = row.projectId
		? {
				value: spaceRepositoryGroupKey({
					projectId: row.projectId,
					repositoryId: row.repositoryId,
					projectName: row.projectName ?? "",
					hostId: row.hostId,
				}),
				label: row.projectName || undefined,
			}
		: { value: UNKNOWN_VALUE };
	const remoteHost = row.hostId ?? row.hostLabel;
	const hasExactLocation =
		Boolean(row.cwd) &&
		(environment === "local" || (environment === "ssh" && Boolean(remoteHost)));
	const location = hasExactLocation
		? {
				value: JSON.stringify([
					"location",
					environment === "ssh" ? (remoteHost ?? null) : null,
					row.cwd,
				]),
				label:
					environment === "ssh" && remoteHost
						? `${row.hostLabel ?? row.hostId} · ${row.cwd}`
						: row.cwd,
			}
		: { value: UNKNOWN_VALUE };
	// A local row's host label is the generic "Local" — the environment's
	// word, not a machine's name — so the machine facet has nothing to add
	// there; only a remote host names one.
	const machine =
		environment === "local"
			? { value: JSON.stringify(["machine", "local"]) }
			: environment === "ssh" && remoteHost
				? {
						value: JSON.stringify(["machine", remoteHost]),
						label: row.hostLabel ?? row.hostId,
					}
				: { value: UNKNOWN_VALUE };
	return {
		updatedAt:
			row.activityAt !== undefined && Number.isFinite(row.activityAt)
				? row.activityAt
				: undefined,
		status: row.displayState ?? "unknown",
		environment,
		repository,
		location,
		space: {
			value: row.desktopId || UNKNOWN_VALUE,
			label: row.desktopName || undefined,
		},
		machine,
		source: row.provider
			? `provider:${row.provider}`
			: row.kind === "ssh"
				? "ssh"
				: "shell",
		branch: row.branch || undefined,
	};
}
