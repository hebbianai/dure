import { invoke } from "@tauri-apps/api/core";
import type { cliRunAccountAnswers } from "@/lib/cli/cliRunAccount";

export function publishCliLaunchAnswers(
	answers: ReturnType<typeof cliRunAccountAnswers> & {
		interactionPreference: "native_cli" | null;
	},
) {
	return invoke<void>("cli_publish_launch_answers", { answers });
}
