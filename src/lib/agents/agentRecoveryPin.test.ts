import { beforeEach, expect, it, vi } from "vitest";
import {
	type RecoveryPinClient,
	writeAgentRecoveryPin,
} from "@/lib/agents/agentRecoveryPin";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const refreshAgentRecovery = vi.hoisted(() => vi.fn());
vi.mock("@/lib/agents/agentRecoveryWaitRuntime", () => ({
	refreshAgentRecovery,
}));

const served = testDureBackendRouteAuthority("team", "process-1", "team");
const opened = testDureBackendRouteAuthority("team", "process-0", "team");

function fakeClient() {
	const recovery = {
		pin: vi.fn<RecoveryPinClient["pin"]>(async (agentId) => ({
			pin: { agentId, pinned: false, pinnedAtMs: null, kept: false },
			routeAuthority: served,
		})),
		setPin: vi.fn<RecoveryPinClient["setPin"]>(async (agentId, pinned) => ({
			agentId,
			pinned,
			pinnedAtMs: pinned ? 10 : null,
			kept: pinned,
		})),
	};
	const client = vi.fn((_backendProfileId: string) => recovery);
	return { client, recovery };
}

beforeEach(() => refreshAgentRecovery.mockReset());

it("writes on the generation that served the pin, then reads its backend again", async () => {
	const { client, recovery } = fakeClient();

	await expect(
		writeAgentRecoveryPin("team", "agent-1", true, { client }),
	).resolves.toEqual({
		agentId: "agent-1",
		pinned: true,
		pinnedAtMs: 10,
		kept: true,
	});

	expect(client).toHaveBeenCalledWith("team");
	expect(recovery.pin).toHaveBeenCalledWith("agent-1");
	expect(recovery.setPin).toHaveBeenCalledWith("agent-1", true, served);
	expect(refreshAgentRecovery).toHaveBeenCalledWith("team");
});

it("writes where a menu read the pin as it opened, without reading again", async () => {
	const { client, recovery } = fakeClient();

	await writeAgentRecoveryPin("team", "agent-1", false, {
		client,
		routeAuthority: opened,
	});

	expect(recovery.pin).not.toHaveBeenCalled();
	expect(recovery.setPin).toHaveBeenCalledWith("agent-1", false, opened);
	expect(refreshAgentRecovery).toHaveBeenCalledWith("team");
});

it("asks for no read when the backend did not take the pin", async () => {
	const { client, recovery } = fakeClient();
	recovery.setPin.mockRejectedValue(new Error("backend changed"));

	await expect(
		writeAgentRecoveryPin("team", "agent-1", true, { client }),
	).rejects.toThrow("backend changed");
	expect(refreshAgentRecovery).not.toHaveBeenCalled();
});
