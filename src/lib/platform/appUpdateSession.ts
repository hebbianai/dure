import { relaunch } from "@tauri-apps/plugin-process";
import { DeferredTextError } from "@/lib/i18n";
import type { AppUpdate, AppUpdateDownloadEvent } from "@/lib/ipc/appUpdateFeed";
import {
	upsertUpdateNotice,
	type UpdateNotice,
} from "@/lib/updates/updateNotice";
import { isNewerVersion } from "@/lib/updates/version";
import { formatBytes } from "@/lib/usage/systemResources";
import { withPreparedAppRestart } from "@/lib/workspace/window/appRestart";
import { RESTART_WOULD_INTERRUPT } from "@/lib/workspace/window/appRestartProtocol";

const restartErrors: Record<string, string> = {
	app_restart_draft_conflict: "platform.updater.draftConflict",
	file_draft_too_large: "panels.fileViewer.draftTooLarge",
	app_restart_documents_changed: "platform.updater.documentsChanged",
	app_restart_window_unresponsive: "platform.updater.windowUnresponsive",
	app_restart_windows_changed: "platform.updater.windowChanged",
	app_restart_window_reloaded: "platform.updater.windowChanged",
	app_restart_cancelled: "platform.updater.preparationCancelled",
	app_restart_preparation_missing: "platform.updater.preparationCancelled",
	app_restart_already_preparing: "platform.updater.restartUnavailable",
	app_restart_lock_unavailable: "platform.updater.restartUnavailable",
	app_restart_owner_missing: "platform.updater.restartUnavailable",
};

/** Owns one signed update resource until replacement or process exit.
 * The owner supplies the notice action and calls `advance()` for each press. */
export class AppUpdateSession {
	private stage:
		| "available"
		| "downloaded"
		| "installed"
		| "restart-requested" = "available";
	private busy = false;
	/** The person cancelled the download under way. */
	private cancelled = false;
	private progress: UpdateNotice["progress"];
	private progressLabel = "common.updating";
	private readonly revision: string;

	constructor(
		private readonly sourceRef: string,
		private readonly update: AppUpdate,
		private readonly action: () => Promise<void>,
	) {
		this.revision = JSON.stringify([update.currentVersion, update.version]);
	}

	/** Nothing has started yet that a newer release must not interrupt. */
	get replaceable(): boolean {
		return (
			!this.busy && (this.stage === "available" || this.stage === "downloaded")
		);
	}

	/** Whether a check result takes over from this release. Offers only move
	 * forward, so a stale feed cannot bring back an older release; verified
	 * bytes stay until a newer release supersedes them. */
	supersededBy(update: AppUpdate | null): boolean {
		if (!this.replaceable) return false;
		if (!update) return this.stage === "available";
		return isNewerVersion(update.version, this.update.version);
	}

	/** Release the native resource; failures surface as a rejection, never a throw. */
	async close(): Promise<void> {
		await this.update.close();
	}

	publish(): void {
		const ready = this.stage !== "available";
		const { currentVersion: since, whatsNew: entries } = this.update;
		upsertUpdateNotice({
			sourceRef: this.sourceRef,
			revision: this.revision,
			importance: "application",
			appRelease: {
				version: this.update.version,
				installed: this.stage === "installed",
				restarts: ready,
				...(entries ? { whatsNew: { since, entries } } : {}),
			},
			title: {
				key: ready
					? "platform.updater.readyToRestart"
					: "platform.updater.updateAvailable",
			},
			description: {
				key: "platform.updater.versionReady",
				vars: { version: this.update.version },
			},
			impact: {
				key: ready
					? "platform.updater.restartImpact"
					: "platform.updater.installImpact",
			},
			details: [
				`${since} → ${this.update.version}`,
				this.update.body?.trim(),
			]
				.filter(Boolean)
				.join("\n\n"),
			...(this.progress ? { progress: this.progress } : {}),
			// Once the restart is being prepared, Esc cancels it in every window.
			...(this.busy && !ready ? { cancel: this.cancel } : {}),
			primaryAction: {
				label: {
					key: ready
						? "platform.updater.restart"
						: "platform.updater.installRestart",
				},
				progressLabel: { key: this.progressLabel },
				disabled: this.stage === "restart-requested",
				completion: "retain",
				run: this.action,
			},
		});
	}

	private report(key: string): void {
		this.progressLabel = key;
		this.progress = { label: { key } };
		this.publish();
	}

	/** Stops the download; `advance()` then offers the update again. */
	readonly cancel = (): void => {
		if (!this.busy || this.stage !== "available") return;
		this.cancelled = true;
		this.update.cancelDownload().catch((error: unknown) => {
			this.cancelled = false;
			console.warn("[updater] could not cancel the download", error);
		});
	};

	/** Download, install and restart, all on one press. After a download the
	 * restart does not cut off a person who went on working meanwhile: the
	 * update then waits, ready, for one more press. */
	async advance(): Promise<void> {
		if (this.busy || this.stage === "restart-requested") return;
		this.busy = true;
		this.cancelled = false;
		const unattended = this.stage === "available";
		let failure = "platform.updater.downloadFailed";
		try {
			if (this.stage === "available") {
				let downloaded = 0;
				let total: number | undefined;
				let lastBucket: number | undefined;
				let firstChunk = true;
				this.report("platform.updater.downloading");
				await this.update.download((event: AppUpdateDownloadEvent) => {
					if (event.event === "Finished") {
						this.report("platform.updater.verifying");
						return;
					}
					if (event.event === "Started") {
						downloaded = 0;
						total = event.data.contentLength ?? undefined;
						lastBucket = undefined;
						firstChunk = true;
					} else downloaded += event.data.chunkLength;
					const knownTotal =
						total !== undefined &&
						Number.isFinite(total) &&
						total > 0 &&
						downloaded <= total;
					const bucket =
						knownTotal && total !== undefined
							? Math.floor((downloaded / total) * 100)
							: Math.floor(downloaded / (1024 * 1024));
					// Publish meaningful byte changes, not thousands of chunk renders or announcements.
					if (
						event.event === "Progress" &&
						!firstChunk &&
						bucket === lastBucket
					)
						return;
					if (event.event === "Progress") firstChunk = false;
					lastBucket = bucket;
					this.progress = {
						label: {
							key: knownTotal
								? "platform.updater.downloadBytesTotal"
								: "platform.updater.downloadBytes",
							vars: {
								downloaded: formatBytes(downloaded),
								total: formatBytes(total ?? 0),
							},
						},
						...(knownTotal && total !== undefined
							? { percent: Math.floor((downloaded / total) * 100) }
							: {}),
					};
					this.publish();
				});
				// Cancelled just as the download ended: it is let go all the same.
				if (this.cancelled) throw new Error("app_update_cancelled");
				// Finished is a transport event; only download() resolution proves signature verification.
				this.stage = "downloaded";
			}
			failure = "platform.updater.prepareFailed";
			this.report("platform.updater.preparing");
			await withPreparedAppRestart(async (verifyPrepared) => {
				if (this.stage === "downloaded") {
					failure = "platform.updater.installFailed";
					this.report("platform.updater.installing");
					await this.update.install();
					this.stage = "installed";
				}
				failure = "platform.updater.prepareFailed";
				await verifyPrepared();
				failure = "platform.updater.restartFailed";
				this.report("platform.updater.restarting");
				await relaunch();
				this.stage = "restart-requested";
				this.publish();
			}, unattended);
		} catch (error) {
			this.busy = false;
			this.progress = undefined;
			this.publish();
			const reason = error instanceof Error ? error.message : String(error);
			if (this.cancelled || reason === RESTART_WOULD_INTERRUPT) return;
			throw new DeferredTextError({
				key: failure,
				vars: {
					// The copy goes on after the cause, with its own full stop.
					error: restartErrors[reason]
						? { key: restartErrors[reason] }
						: reason.replace(/[.。]\s*$/, ""),
				},
			});
		} finally {
			this.busy = false;
		}
	}
}
