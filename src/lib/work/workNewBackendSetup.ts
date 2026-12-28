import type { BackendActionRun } from "@/lib/platform/backendActions";
import type { BackendHostRow } from "@/lib/platform/backendHostRows";
import type { SshHostConfig } from "@/types";
import type { NewAgentChoices } from "./newAgentDraft";

export type WorkNewBackendSetup = {
	host: SshHostConfig;
	/** Only a line with a profile opens the setup dialog. */
	profileId?: string;
} & (
	| {
			message:
				| "work.new.needsBackend"
				| "work.new.backendPassword"
				| "work.new.backendWindows";
			run?: never;
	  }
	| { message?: never; run: BackendActionRun }
);

/** Whether New offers to start in the server's terminal instead. */
export function startsInTerminal(setup: WorkNewBackendSetup | undefined): boolean {
	return setup?.message === "work.new.backendPassword" || setup?.message === "work.new.backendWindows";
}

/** New uses the same offer for every setup note. The catalog and watch
 * decide whether the selected Host needs one, even for a failed route. */
export function workNewBackendSetup(
	place: Pick<NewAgentChoices, "hostId" | "cloud" | "cloudIfPossible">,
	row: BackendHostRow | undefined,
	run: BackendActionRun | undefined,
	supported: boolean,
): WorkNewBackendSetup | undefined {
	if (
		place.cloud ||
		place.cloudIfPossible ||
		row?.kind !== "host" ||
		row.host.id !== place.hostId
	)
		return;
	const { host, setup } = row;
	if (
		setup.kind === "checking" ||
		(setup.kind === "blocked" && setup.reason === "unreadable")
	)
		return;
	if (!supported) return { host, message: "work.new.backendWindows" };
	if (setup.kind === "blocked")
		return { host, message: "work.new.backendPassword" };
	if (run && run.phase !== "failed") return { host, run };
	const { profileId } = setup;
	return run
		? { host, profileId, run }
		: { host, profileId, message: "work.new.needsBackend" };
}
