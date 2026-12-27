// The repositories whose cloud agents may push without the person being asked
// each time (#4429). The app's own commands write the answer, and only for the
// main window; the backend reads it.
import { invoke } from "@tauri-apps/api/core";
import type { CloudRepositorySeenBy } from "@/lib/agents/chat/cloudResult";

export interface CloudPushGrant {
	/** `owner/name` on GitHub. */
	readonly repository: string;
	/** Who could see it, as the person was told. */
	readonly seenBy: CloudRepositorySeenBy;
	readonly atMs: number;
}

export const cloudPushGrants = () => invoke<CloudPushGrant[]>("cloud_push_grants");

export const allowCloudPush = (repository: string, seenBy: CloudRepositorySeenBy) =>
	invoke<void>("cloud_push_allow", { repository, seenBy });

export const takeBackCloudPush = (repository: string) =>
	invoke<void>("cloud_push_take_back", { repository });
