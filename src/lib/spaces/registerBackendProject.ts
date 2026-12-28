import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { computePromptIdentity } from "@/lib/agents/promptIdentity";
import { t } from "@/lib/i18n";
import {
	answerSharedProject,
	createDureBackendRequester,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { asRecord } from "@/lib/payloadGuards";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { Project } from "@/types";

export async function registerBackendProject(
	project: Project,
	routeAuthority: DureBackendRouteAuthorityV1,
): Promise<void> {
	const { promptDigest } = await computePromptIdentity(project.path);
	const request = createDureBackendRequester({
		profileId: routeAuthority.profileId,
		invalidResponseCode: "agent_run_response_invalid",
		invalidResponseMessage: t("ipc.dureRun.invalidResponse"),
		backendChangedCode: "agent_run_backend_changed",
		backendChangedMessage: t("ipc.dureBackend.generationChanged"),
		requestFailedCode: "agent_run_transport_failed",
		requestFailedMessage: t("ipc.dureRun.requestFailed"),
	});
	try {
		await request(
			"projects.register",
			{
				schemaVersion: 1,
				projectId: promptDigest.slice("sha256:".length),
				displayName: project.name,
				root: project.path,
			},
			{ kind: "exact", authority: routeAuthority },
		);
	} catch (error) {
		// A CLI registration or another writer can own this root under
		// another ID. The Run resolves it by path on its next attempt.
		if (asRecord(error)?.code !== "backend_project_registration_conflict") throw error;
	}
}

export class ChooseAnotherFolder extends Error {
	override name = "ChooseAnotherFolder";
}

/** The folder the person picks, once `use` takes it. "Choose another folder"
 * opens the picker again; closing the picker ends it with nothing. */
export async function pickUntilUsed<T>(
	pick: () => Promise<unknown>,
	use: (directory: string) => Promise<T>,
): Promise<T | undefined> {
	for (;;) {
		const directory = await pick();
		if (typeof directory !== "string" || !directory) return undefined;
		try {
			return await use(directory);
		} catch (error) {
			if (!(error instanceof ChooseAnotherFolder)) throw error;
		}
	}
}

/** Only where the person chose the folder is there a way to ask. A Run, even in
 * main, has none. */
export async function admitWindowsProject(
	project: Project,
	ask?: (path: string) => Promise<boolean>,
): Promise<void> {
	if (detectDesktopPlatform() !== "windows") return;
	// Only this refusal keeps the folder out. A backend that still starts, or
	// another refusal, comes up at an agent's start, as on macOS and Linux.
	const route = await resolveSelectedDureBackendRouteAuthority("local").catch(() => undefined);
	if (!route) return;
	try {
		await registerBackendProject(project, route);
	} catch (error) {
		if (asRecord(error)?.code !== "backend_project_root_writable_by_others") return;
		const identity = asRecord(asRecord(error)?.details)?.sharedProjectId;
		if (
			typeof identity !== "string" ||
			!ask || route.target.source !== "local" ||
			getCurrentWebviewWindow().label !== "main"
		) throw error;
		const allow = await ask(project.path);
		await answerSharedProject(project.path, identity, allow);
		if (!allow) throw new ChooseAnotherFolder();
		await registerBackendProject(project, route);
	}
}
