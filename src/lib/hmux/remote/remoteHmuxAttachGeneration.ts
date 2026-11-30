import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import type { HmuxManagedStopFenceV1 } from "@/types";
import type { RemoteHmuxCatalogSessionV1 } from "./remoteHmuxBroker";

export function requireRemoteHmuxAttachGeneration(
	session: RemoteHmuxCatalogSessionV1,
	expectedFence: HmuxManagedStopFenceV1 | undefined,
): void {
	if (session.sessionClass === "managed" && !expectedFence) {
		throw new Error("remote_hmux_managed_attach_fence_missing");
	}
	if (
		expectedFence &&
		(session.sessionClass !== "managed" ||
			!sameHmuxManagedGeneration(session, expectedFence))
	) {
		throw new Error("remote_hmux_managed_attach_generation_changed");
	}
}
