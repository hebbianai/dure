// What the app's own channel CLI runs for a backend profile. Settings →
// Backends' Set up first checks the Host (`dure backend check <ID> --host
// <HOST>`), then runs `dure backend install <ID> --host <HOST>`, which
// installs this app's release on that SSH Host and pins a profile linked to
// it (#1949); Update runs `dure backend update <ID>`, which installs it on the
// host the profile reaches; Pin again runs `dure backend repin <ID>`, which
// pins the profile to the backend now running there (#1751, #1932), and the
// backends watch runs it with `--if-updated` by itself (#1995). Removing a
// Host runs `dure profiles remove <ID>` for its backend's profile. Update and
// Pin again go through that profile's pinned files alone.

import { Channel, invoke } from "@tauri-apps/api/core";
import { isBackendReleaseVersion } from "@/lib/ipc/dureBackendRelease";
import { asRecord as record } from "@/lib/payloadGuards";

const BACKEND_UPDATE_STAGES = [
	"download",
	"install",
	"connect",
	"check",
] as const;
type BackendUpdateStage = (typeof BACKEND_UPDATE_STAGES)[number];

export interface BackendUpdateProgress {
	readonly stage: BackendUpdateStage;
	/** The package, while it downloads. */
	readonly name?: string;
}

export type BackendActionOutcome =
	| {
			readonly kind: "done";
			/** The release the backend runs after an update; null after a
			 * re-pin, which installs nothing. */
			readonly version: string | null;
	  }
	| {
			readonly kind: "refused";
			/** The CLI's own code, or the app's when the CLI gave none. */
			readonly code: string;
			/** The CLI's English sentence, for the details. */
			readonly message: string;
			/** The server is on and took no key. */
			readonly login?: RefusedLogin;
			/** The server is on and showed another key than the trusted one. */
			readonly serverKeyRefused?: true;
			/** What an older-release refusal compared: the release running on
			 * the host, and the one this computer pinned. */
			readonly releases?: { readonly running: string; readonly pinned: string };
	  };

const REFUSED_LOGINS = [
	"keyRejected",
	"noKeyAccepted",
	"agentUnreachable",
	"noAgent",
	"other",
] as const;

/** Why a server that is on took none of this computer's keys; `other` when
 * only the CLI's own sentence says it. */
export type RefusedLogin =
	| { readonly reason: (typeof REFUSED_LOGINS)[number] }
	| {
			/** Other accounts may open the key file, so `ssh` passed over it. */
			readonly reason: "keyFileOpen";
			readonly keyFile: string;
			/** Closes it, in PowerShell. */
			readonly command: string;
	  };

function refusedLogin(value: unknown): RefusedLogin | undefined {
	const login = record(value);
	if (!login) return;
	const { keyFile, command } = login;
	if (login.reason === "keyFileOpen" && typeof keyFile === "string" && typeof command === "string")
		return { reason: "keyFileOpen", keyFile, command };
	return { reason: REFUSED_LOGINS.find((known) => known === login.reason) ?? "other" };
}

const ACTION_FAILED = "backend_update_failed";

function progress(value: unknown): BackendUpdateProgress | null {
	const message = record(value);
	const stage = BACKEND_UPDATE_STAGES.find((known) => known === message?.stage);
	if (!stage) return null;
	return typeof message?.name === "string"
		? { stage, name: message.name }
		: { stage };
}

/** The CLI's refusal, or a failed action when it gave none. */
function refused(
	error: unknown,
): Extract<BackendActionOutcome, { kind: "refused" }> {
	const refusal = record(error);
	const releases = record(refusal?.releases);
	const login = refusedLogin(refusal?.login);
	return {
		kind: "refused",
		code: typeof refusal?.code === "string" ? refusal.code : ACTION_FAILED,
		message:
			typeof refusal?.message === "string" ? refusal.message : String(error),
		...(login && { login }),
		...(refusal?.serverKeyRefused === true && { serverKeyRefused: true }),
		...(releases &&
			isBackendReleaseVersion(releases.running) &&
			isBackendReleaseVersion(releases.pinned) && {
				releases: { running: releases.running, pinned: releases.pinned },
			}),
	};
}

/** Runs `command`, an action that installs this app's release, telling
 * `onStage` of each stage as it starts: the release now running, or the CLI's
 * refusal. */
async function installRelease(
	command: string,
	args: Record<string, string>,
	onStage: (progress: BackendUpdateProgress) => void,
): Promise<BackendActionOutcome> {
	const channel = new Channel<unknown>();
	channel.onmessage = (value) => {
		const stage = progress(value);
		if (stage) onStage(stage);
	};
	try {
		const answer = record(
			await invoke(command, { ...args, onStage: channel }),
		);
		return typeof answer?.version === "string"
			? { kind: "done", version: answer.version }
			: { kind: "refused", code: ACTION_FAILED, message: "" };
	} catch (error) {
		return refused(error);
	}
}

/** Runs `command`, an action that installs nothing, with `args`. */
async function changeProfile(
	command: string,
	args: { readonly profileId: string } & Record<string, unknown>,
): Promise<BackendActionOutcome> {
	try {
		await invoke(command, args);
		return { kind: "done", version: null };
	} catch (error) {
		return refused(error);
	}
}

/** What a check of an SSH Host found (`dure backend check`). */
export type BackendSetupCheck =
	| {
			readonly kind: "checked";
			/** The room the install needs in the host's home, and what is free
			 * there; unknown when the host was refused before the release was
			 * read, or did not say. */
			readonly neededBytes: number | null;
			readonly freeBytes: number | null;
			/** Whether the host ends this user's processes at logout and the
			 * user doesn't linger there: agents there stop at logout, and the
			 * install first asks the host to let the user linger. */
			readonly stopsAtLogout: boolean;
			/** Why the host can't take this release; null when it can. */
			readonly refusal: { readonly code: string; readonly message: string } | null;
	  }
	| Extract<BackendActionOutcome, { kind: "refused" }>;

const byteCount = (value: unknown): number | null =>
	Number.isSafeInteger(value) && Number(value) >= 0 ? Number(value) : null;

/** Whether this app's release would install on registered SSH Host `hostId`
 * as profile `profileId`, and the room it needs there. Changes nothing.
 * Full app windows only. */
export async function checkDureBackendSetup(
	hostId: string,
	profileId: string,
): Promise<BackendSetupCheck> {
	try {
		const answer = record(
			await invoke("dure_backend_setup_check", { hostId, profileId }),
		);
		const refusal = record(answer?.refusal);
		return {
			kind: "checked",
			neededBytes: byteCount(answer?.neededBytes),
			freeBytes: byteCount(answer?.freeBytes),
			stopsAtLogout: answer?.stopsAtLogout === true,
			refusal:
				refusal && typeof refusal.code === "string"
					? {
							code: refusal.code,
							message: typeof refusal.message === "string" ? refusal.message : "",
						}
					: null,
		};
	} catch (error) {
		return refused(error);
	}
}

/** Sets up this app's release on registered SSH Host `hostId` as backend
 * profile `profileId`, linked to that Host. Full app windows only. */
export function setupDureBackend(
	hostId: string,
	profileId: string,
	onStage: (progress: BackendUpdateProgress) => void,
): Promise<BackendActionOutcome> {
	return installRelease("dure_backend_setup", { hostId, profileId }, onStage);
}

/** Updates the backend profile `profileId` reaches to this app's release.
 * `onStage` hears each stage as it starts. Full app windows only; another
 * window's action on the same backend is refused while it runs. */
export function updateDureBackend(
	profileId: string,
	onStage: (progress: BackendUpdateProgress) => void,
): Promise<BackendActionOutcome> {
	return installRelease("dure_backend_update", { profileId }, onStage);
}

/** Pins profile `profileId` to the backend now running on its host, after
 * another generation replaced the one it pinned. Full app windows only. */
export function repinDureBackend(
	profileId: string,
): Promise<BackendActionOutcome> {
	return changeProfile("dure_backend_repin", { profileId });
}

/** Pins profile `profileId` again from the keys the app trusts for SSH Host
 * `hostId` now, the Host it is linked to, once it pins no host key (#2232).
 * Full app windows only. */
export function pinDureBackendAgain(
	hostId: string,
	profileId: string,
): Promise<BackendActionOutcome> {
	return changeProfile("dure_backend_pin_again", { hostId, profileId });
}

/** Pins profile `profileId` again only when the CLI finds the install it
 * pinned there, on the same or a newer release: another computer updated it.
 * Its refusal names the check that failed. Full app windows only; an app
 * whose native side predates it refuses the command. */
export function repinDureBackendIfUpdated(
	profileId: string,
): Promise<BackendActionOutcome> {
	return changeProfile("dure_backend_repin_if_updated", { profileId });
}

/** Takes SSH profile `profileId` out of this computer's backend profiles,
 * with its link to a Host; the backend on that host keeps running. Full app
 * windows only. */
export function removeDureBackendProfile(
	profileId: string,
): Promise<BackendActionOutcome> {
	return changeProfile("dure_backend_profile_remove", { profileId });
}
