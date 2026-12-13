// Settings → Backends' Update (#1751): the app's own channel CLI runs
// `dure backend update <ID>`, which installs this app's release on the host
// the profile reaches, through that profile's pinned files alone.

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

export type BackendUpdateOutcome =
	| {
			readonly kind: "updated";
			readonly version: string;
			readonly previousVersion: string | null;
	  }
	| {
			readonly kind: "refused";
			/** The CLI's own code, or the app's when the CLI gave none. */
			readonly code: string;
			/** The CLI's English sentence, for the details. */
			readonly message: string;
	  };

const UPDATE_FAILED = "backend_update_failed";

function progress(value: unknown): BackendUpdateProgress | null {
	const message = record(value);
	const stage = BACKEND_UPDATE_STAGES.find((known) => known === message?.stage);
	if (!stage) return null;
	return typeof message?.name === "string"
		? { stage, name: message.name }
		: { stage };
}

/** Updates the backend profile `profileId` reaches to this app's release.
 * `onStage` hears each stage as it starts. Full app windows only; another
 * window's update of the same backend is refused while it runs. */
export async function updateDureBackend(
	profileId: string,
	onStage: (progress: BackendUpdateProgress) => void,
): Promise<BackendUpdateOutcome> {
	const channel = new Channel<unknown>();
	channel.onmessage = (value) => {
		const stage = progress(value);
		if (stage) onStage(stage);
	};
	try {
		const answer = record(
			await invoke("dure_backend_update", { profileId, onStage: channel }),
		);
		const previous = answer?.previousVersion;
		if (
			typeof answer?.version === "string" &&
			(previous === null || typeof previous === "string")
		) {
			return {
				kind: "updated",
				version: answer.version,
				previousVersion: previous,
			};
		}
		return { kind: "refused", code: UPDATE_FAILED, message: "" };
	} catch (error) {
		const refusal = record(error);
		return {
			kind: "refused",
			code: typeof refusal?.code === "string" ? refusal.code : UPDATE_FAILED,
			message:
				typeof refusal?.message === "string" ? refusal.message : String(error),
		};
	}
}
