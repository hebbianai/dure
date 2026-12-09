// Whether the team space shows at all, from one switch the backend reports:
// its phone hub lists `team_link.v1` while the team organizations' link may
// start here (today a debug build run with DURE_QA_TEAM_LINK=1). A release
// shows nothing that cannot work yet, and turning the link on brings the
// tab and the ways in at once. Never a flag of the window's own.
import { createDureBackendRequester } from "@/lib/ipc/dureBackend";

/** What the phone hub says of the team space on this computer. */
export interface TeamSpaceStatus {
	/** The team link may start: the ways in (create, join) show. */
	link: boolean;
	/** How many team organizations this computer's backend hosts. */
	hosted: number;
}

const OFF: TeamSpaceStatus = { link: false, hosted: 0 };

const request = createDureBackendRequester({
	profileId: "local",
	invalidResponseCode: "team_space_response_invalid",
	invalidResponseMessage: "Dure backend returned an invalid phone hub response.",
	backendChangedCode: "team_space_backend_changed",
	backendChangedMessage: "Dure backend changed while the phone hub was being read.",
	requestFailedCode: "team_space_transport_failed",
	requestFailedMessage: "The phone hub request could not reach the Dure backend.",
});

const listed = (value: unknown, key: string): readonly unknown[] => {
	const field = typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
	return Array.isArray(field) ? field : [];
};

/** The phone hub's word: off without the team link, and `undefined` when
 * it could not give one (no hub, or no answer), which shows no team space
 * either but is asked again. */
export async function readTeamSpace(): Promise<TeamSpaceStatus | undefined> {
	try {
		const { result } = await request("phone_hub.status", { schemaVersion: 1 });
		if (!listed(result, "features").includes("team_link.v1")) return OFF;
		const hosted = await request("phone_hub.team_list", { schemaVersion: 1 })
			.then(({ result: list }) => listed(list, "organizations").length)
			.catch(() => 0);
		return { link: true, hosted };
	} catch {
		return undefined;
	}
}

/** Whether the Channels tab shows: the link may start, and this device has
 * joined a workspace or its backend hosts one. An empty tab would only take
 * room. */
export function channelsTabShown(status: TeamSpaceStatus, joined: number): boolean {
	return status.link && (joined > 0 || status.hosted > 0);
}
