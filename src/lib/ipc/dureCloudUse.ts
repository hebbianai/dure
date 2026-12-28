// The repositories whose tasks go to the cloud when it suits them (#4429). The
// app's own commands write the answer, and only for the main window; the
// backend reads it at each start.
import { invoke } from "@tauri-apps/api/core";

export interface CloudUseGrant {
	/** `owner/name` on GitHub. */
	readonly repository: string;
	/** The providers whose clouds the person was told of. */
	readonly clouds: readonly string[];
	readonly atMs: number;
}

export const cloudUseGrants = () => invoke<CloudUseGrant[]>("cloud_use_grants");

export const allowCloudUse = (repository: string, clouds: readonly string[]) =>
	invoke<void>("cloud_use_allow", { repository, clouds });

/** Not asked about these clouds again. */
export const declineCloudUse = (repository: string, clouds: readonly string[]) =>
	invoke<void>("cloud_use_decline", { repository, clouds });

export const takeBackCloudUse = (repository: string) =>
	invoke<void>("cloud_use_take_back", { repository });
