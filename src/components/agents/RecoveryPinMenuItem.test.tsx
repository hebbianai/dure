// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { RecoveryPinMenuItem } from "@/components/agents/RecoveryPinMenuItem";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

vi.mock("@/components/agents/useAgentIndex", () => ({
	useIndexedAgent: (agentId: string) => ({
		id: agentId,
		projectId: "project-1",
	}),
}));
vi.mock("@/lib/agents/agentRuntimeProfileSwitch", () => ({
	agentRuntimeTransitionBackendProfileId: () => "team",
}));

const routeAuthority = testDureBackendRouteAuthority(
	"team",
	"process-1",
	"team",
);

function pin(pinned: boolean, kept = pinned) {
	return { agentId: "agent-1", pinned, pinnedAtMs: pinned ? 7 : null, kept };
}

function client(read: () => Promise<unknown>) {
	const backend = {
		pin: vi.fn(read) as never,
		setPin: vi.fn(async (_agentId: string, pinned: boolean) => pin(pinned)),
	};
	return backend as {
		pin: ReturnType<typeof vi.fn>;
		setPin: ReturnType<typeof vi.fn>;
	};
}

function renderItem(backend: ReturnType<typeof client>) {
	return render(
		<DropdownMenu open>
			<DropdownMenuTrigger>account</DropdownMenuTrigger>
			<DropdownMenuContent>
				<RecoveryPinMenuItem
					agentId="agent-1"
					open
					client={() => backend as never}
				/>
			</DropdownMenuContent>
		</DropdownMenu>,
	);
}

const item = () =>
	screen.queryByRole("menuitemcheckbox", {
		name: new RegExp(t("agents.account.keepOnAccount")),
	});

afterEach(cleanup);

it("reads the agent's pin as the menu opens and keeps it on its account on request", async () => {
	const backend = client(async () => ({ pin: pin(false), routeAuthority }));
	renderItem(backend);
	await waitFor(() =>
		expect(item()?.getAttribute("aria-checked")).toBe("false"),
	);
	expect(backend.pin).toHaveBeenCalledWith("agent-1");
	await act(async () => {
		fireEvent.click(item()!);
	});
	// Against the backend generation that served the pin.
	expect(backend.setPin).toHaveBeenCalledWith("agent-1", true, routeAuthority);
	await waitFor(() =>
		expect(item()?.getAttribute("aria-checked")).toBe("true"),
	);
	// The menu stays open: the person sees the switch flip.
	expect(item()).toBeTruthy();
	expect(backend.pin).toHaveBeenCalledOnce();
});

it("reads on for an account not allowed for recovery, and turning it off lets recovery move the agent", async () => {
	const backend = client(async () => ({
		pin: pin(false, true),
		routeAuthority,
	}));
	renderItem(backend);
	await waitFor(() =>
		expect(item()?.getAttribute("aria-checked")).toBe("true"),
	);
	await act(async () => {
		fireEvent.click(item()!);
	});
	expect(backend.setPin).toHaveBeenCalledWith("agent-1", false, routeAuthority);
	await waitFor(() =>
		expect(item()?.getAttribute("aria-checked")).toBe("false"),
	);
});

it("offers nothing when the agent's backend keeps no pins", async () => {
	const backend = client(async () => {
		throw new DureBackendRequestError(
			"backend_transport_capability_missing",
			"missing",
			{ kind: "capability" } as never,
			{ capability: "account_recovery.boundary.v1" },
		);
	});
	renderItem(backend);
	await waitFor(() => expect(backend.pin).toHaveBeenCalled());
	await act(async () => {});
	expect(item()).toBeNull();
});

it("says when it could not read or change the pin", async () => {
	const backend = client(async () => {
		throw new Error("offline");
	});
	renderItem(backend);
	await waitFor(() =>
		expect(
			screen.getByText(t("agents.account.keepOnAccountFailed")),
		).toBeTruthy(),
	);
	expect(item()?.getAttribute("aria-disabled")).toBe("true");
});
