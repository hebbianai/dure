import { Channel, invoke, Resource } from "@tauri-apps/api/core";
import type { UiPrefs } from "@/lib/settings/uiPrefs";

/** Whether this app takes every version from the Beta feed rather than only
 * those promoted to Stable (#2865). Unset is Beta: until the first Stable
 * version exists, everyone who has the app is on Beta. */
export function getsBetaVersions(
	prefs: Pick<UiPrefs, "appUpdateBeta">,
): boolean {
	return prefs.appUpdateBeta !== false;
}

export type AppUpdateDownloadEvent =
	| { event: "Started"; data: { contentLength?: number | null } }
	| { event: "Progress"; data: { chunkLength: number } }
	/** The transfer is over; the signature is not checked yet. */
	| { event: "Finished" };

interface AppUpdateOffer {
	rid: number;
	currentVersion: string;
	version: string;
	body?: string | null;
}

/** One offered release. The Tauri adapter holds it and its package, which
 * `close()` lets go of too (`src-tauri/src/app_update.rs`). */
export class AppUpdate {
	private readonly rid: number;
	readonly currentVersion: string;
	readonly version: string;
	readonly body?: string;

	constructor(offer: AppUpdateOffer) {
		this.rid = offer.rid;
		this.currentVersion = offer.currentVersion;
		this.version = offer.version;
		this.body = offer.body ?? undefined;
	}

	/** Resolves once the package is here and its signature is checked. */
	async download(
		onEvent: (event: AppUpdateDownloadEvent) => void,
	): Promise<void> {
		await invoke("app_update_download", {
			rid: this.rid,
			onEvent: new Channel(onEvent),
		});
	}

	/** Stops the download, or lets go of a finished one. A `download()` under
	 * way rejects. */
	async cancelDownload(): Promise<void> {
		await invoke("app_update_cancel", { rid: this.rid });
	}

	async install(): Promise<void> {
		await invoke("app_update_install", { rid: this.rid });
	}

	async close(): Promise<void> {
		await new Resource(this.rid).close();
	}
}

/** The release on the chosen feed that is newer than this app, or null. The
 * Tauri adapter owns both feed URLs. */
export async function checkAppUpdateFeed(
	beta: boolean,
): Promise<AppUpdate | null> {
	const offer = await invoke<AppUpdateOffer | null>("app_update_check", {
		beta,
	});
	return offer ? new AppUpdate(offer) : null;
}
