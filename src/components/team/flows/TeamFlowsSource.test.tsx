// @vitest-environment jsdom
import { act, render } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useOptionalTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import {
	type TeamFlowsCalls,
	TeamFlowsSource,
} from "@/components/team/flows/TeamFlowsSource";
import type {
	TeamClientState,
	TeamClientStore,
} from "@/lib/team/client/teamClientStore";
import { emptyWorkspace } from "@/lib/team/client/workspaceState";
import type { TeamFlowsSource as Source } from "@/lib/team/flows/flowsModel";

/** A store that holds `ids`' workspaces, empty, and says what it was asked
 * to read again. */
function store(ids: string[] = []) {
	const state: TeamClientState = {
		workspaces: new Map(ids.map((id) => [id, emptyWorkspace({ id, name: id, principal: "prn-ada" })])),
		read: true,
	};
	return {
		subscribe: () => () => {},
		getState: () => state,
		refresh: vi.fn(async () => {}),
	} as unknown as TeamClientStore & { refresh: ReturnType<typeof vi.fn> };
}

function calls(joins: unknown[] = []): TeamFlowsCalls {
	return {
		join: {
			invite: vi.fn(),
			invites: vi.fn(async () => []),
			cancelInvite: vi.fn(),
			waiting: vi.fn(async () => []),
			admit: vi.fn(async () => ({ leftOut: [] })),
			refuse: vi.fn(),
			readLink: vi.fn(),
			join: vi.fn(),
			joins: vi.fn(async () => joins),
			confirmMatch: vi.fn(),
			cancelJoin: vi.fn(),
			dismissJoin: vi.fn(),
		},
		workspace: {
			create: vi.fn(),
			hosted: vi.fn(async () => []),
			deleteHosted: vi.fn(),
			removeMember: vi.fn(),
			leave: vi.fn(),
			phones: vi.fn(async () => []),
			space: vi.fn(async () => ({})),
			freeze: vi.fn(),
			unfreeze: vi.fn(),
			forgettable: vi.fn(async (): Promise<unknown> => []),
			forget: vi.fn(),
		},
	};
}

function Probe({ seen }: { seen: (Source | null)[] }) {
	seen.push(useOptionalTeamFlows());
	return null;
}

function mount(held: TeamClientStore, made: TeamFlowsCalls) {
	const seen: (Source | null)[] = [];
	const view = render(
		<TeamFlowsSource store={held} calls={made}>
			<Probe seen={seen} />
		</TeamFlowsSource>,
	);
	return { seen, view };
}

describe("TeamFlowsSource", () => {
	it("gives nothing until its join half is made, then one source, and nothing without calls", async () => {
		const { seen } = mount(store(), calls());
		expect(seen[0]).toBeNull();
		await act(async () => {});
		expect(seen[seen.length - 1]).not.toBeNull();
		const bare = render(
			<TeamFlowsSource>
				<span />
			</TeamFlowsSource>,
		);
		bare.unmount();
	});

	it("reads a workspace's people again once someone is admitted", async () => {
		const held = store();
		const { seen } = mount(held, calls());
		await act(async () => {});
		const source = seen[seen.length - 1];
		await act(async () => {
			await source?.actions.admit("org-1", "prn-zoe");
		});
		expect(held.refresh).toHaveBeenCalledWith("org-1");
	});

	it("says which workspaces may be forgotten here, and why, each by its id", async () => {
		const made = calls();
		made.workspace.forgettable = vi.fn(async () => [
			{ organization: "org-b", because: "silent", sinceMs: 5 },
		]);
		const { seen } = mount(store(["org-a", "org-b"]), made);
		await act(async () => {});
		const workspaces = seen[seen.length - 1]?.snapshot.workspaces ?? [];
		expect(workspaces.map(({ id, stranded }) => ({ id, stranded }))).toEqual([
			{ id: "org-a", stranded: undefined },
			{ id: "org-b", stranded: { because: "silent", sinceMs: 5 } },
		]);
	});

	it("lists the workspaces again once for a join that reached one the store does not hold", async () => {
		const held = store();
		const joined = {
			id: "join-1",
			organizationName: "Harbor",
			inviterName: "Ada",
			displayName: "Zoe",
			progress: { stage: "joined", organization: "org-new" },
		};
		const { view } = mount(held, calls([joined]));
		await act(async () => {});
		expect(held.refresh).toHaveBeenCalledTimes(1);
		view.rerender(
			<TeamFlowsSource store={held} calls={calls([joined])}>
				<span />
			</TeamFlowsSource>,
		);
		await act(async () => {});
		// The same join, read again by a new join half: not listed again.
		expect(held.refresh).toHaveBeenCalledTimes(1);
	});
});
