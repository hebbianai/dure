// Settings → Backends' Update and Pin again (#1751, #1932): the app's own
// channel CLI runs `dure backend update <ID>`, which installs this app's
// release on the host the profile reaches, or `dure backend repin <ID>`,
// which pins the profile to the backend now running there. Both go through
// that profile's pinned files alone.

import { Channel, invoke } from "@tauri-apps/api/core";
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
	  };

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
function refused(error: unknown): BackendActionOutcome {
	const refusal = record(error);
	return {
		kind: "refused",
		code: typeof refusal?.code === "string" ? refusal.code : ACTION_FAILED,
		message:
			typeof refusal?.message === "string" ? refusal.message : String(error),
	};
}

/** Updates the backend profile `profileId` reaches to this app's release.
 * `onStage` hears each stage as it starts. Full app windows only; another
 * window's update or re-pin of the same backend is refused while it runs. */
export async function updateDureBackend(
	profileId: string,
	onStage: (progress: BackendUpdateProgress) => void,
): Promise<BackendActionOutcome> {
	const channel = new Channel<unknown>();
	channel.onmessage = (value) => {
		const stage = progress(value);
		if (stage) onStage(stage);
	};
	try {
		const answer = record(
			await invoke("dure_backend_update", { profileId, onStage: channel }),
		);
		return typeof answer?.version === "string"
			? { kind: "done", version: answer.version }
			: { kind: "refused", code: ACTION_FAILED, message: "" };
	} catch (error) {
		return refused(error);
	}
}

/** Pins profile `profileId` to the backend now running on its host, after
 * another generation replaced the one it pinned. Full app windows only. */
export async function repinDureBackend(
	profileId: string,
): Promise<BackendActionOutcome> {
	try {
		await invoke("dure_backend_repin", { profileId });
		return { kind: "done", version: null };
	} catch (error) {
		return refused(error);
	}
}
