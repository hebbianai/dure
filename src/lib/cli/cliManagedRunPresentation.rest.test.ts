import { expect, it, vi } from "vitest";

const paneAttachmentStatus = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/ipc", async (importOriginal) => {
	const original = await importOriginal<typeof import("@/lib/ipc")>();
	return { ...original, hmux: { ...original.hmux, paneAttachmentStatus } };
});

import { cliManagedRunPresentationDependencies } from "@/lib/cli/cliManagedRunPresentation";
import {
	publishRestingSpaces,
	useSpacesRest,
} from "@/lib/workspace/desktop/spacesRest";

it("wakes the resting Space a Run's pane opens in, so that the pane attaches", async () => {
	publishRestingSpaces(["space-a", "space-b"]);
	paneAttachmentStatus.mockImplementation(
		async (ownerId: string, sessionId: string, workspaceId: string) => ({
			ownerId,
			sessionId,
			workspaceId,
			state: useSpacesRest.getState().awake.includes("space-a")
				? "attached"
				: "detached",
		}),
	);
	await expect(
		cliManagedRunPresentationDependencies.waitForAttachment({
			desktopId: "space-a",
			panelId: "agent:a",
			sessionId: "session-a",
			workspaceId: "workspace-a",
		}),
	).resolves.toMatchObject({ state: "attached" });
	expect(useSpacesRest.getState().awake).toEqual(["space-a"]);
});
