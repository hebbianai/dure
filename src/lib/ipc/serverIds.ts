/**
 * The IDs this app pinned for the servers it signs the person's answers for
 * (#3460). The native side is `src-tauri/src/hub/server_ids.rs`.
 */
import { invoke } from "@tauri-apps/api/core";
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";

/** A server that reports an ID this app hasn't pinned: no answer goes to it. */
export interface ServerIdNotice {
	readonly profileId: string;
	/** What it says of itself, which the person confirms. */
	readonly said: unknown;
	/** What is new: its first ID, another ID, or another login or host key. */
	readonly news: "first" | "id" | "account";
	/** The profile of the other server that reports the same one. */
	readonly sharedWith: string | null;
}

/** A phone hub has its own ID. A folder answer is signed for the backend. */
export function backendIdNotice(notices: readonly ServerIdNotice[], profileId?: string) {
	return notices.find(({ profileId: id, said }) =>
		id === profileId && nonEmptyString(asRecord(asRecord(said)?.ids)?.backend),
	);
}

export const serverIdNotices = () => invoke<ServerIdNotice[]>("hub_server_id_notices");

/** The person confirms what `notice` showed. Only the main window may. */
export const confirmServerId = ({ profileId, said }: ServerIdNotice) =>
	invoke<void>("hub_server_id_confirm", { profileId, said });
