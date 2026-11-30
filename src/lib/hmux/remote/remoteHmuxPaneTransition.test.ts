import { describe, expect, it } from "vitest";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import {
	acceptRemoteHmuxAttachReceipt,
	beginRemoteHmuxPaneTransition,
	isRemoteHmuxPaneTransitionV1,
} from "@/lib/hmux/remote/remoteHmuxPaneTransition";

describe("remote Hmux pane transition", () => {
	const source = hmuxStandaloneBinding("local-session", "local-workspace");
	const target = remoteHmuxStandaloneBinding(
		"remote-session",
		"remote-workspace",
		"ssh-host-1",
		"bridge-nonce",
	);

	it("keeps local bindings compatible and persists only remote runtime identity", () => {
		expect(source).toEqual({
			schemaVersion: 1,
			runtime: "hmux_standalone_v1",
			source: "local",
			hostId: "local",
			sessionId: "local-session",
			workspaceId: "local-workspace",
		});
		expect(target).toEqual({
			schemaVersion: 1,
			runtime: "hmux_standalone_v1",
			source: "ssh",
			hostId: "ssh-host-1",
			sessionId: "remote-session",
			workspaceId: "remote-workspace",
			commandBridgeNonce: "bridge-nonce",
		});
	});

	it("rejects transport material and incomplete identity in an attach receipt", () => {
		const preparing = beginRemoteHmuxPaneTransition(
			source,
			"ssh-host-1",
			"create-1",
		);
		const secretBearing = { ...target, authToken: "must-never-persist" };

		expect(
			acceptRemoteHmuxAttachReceipt(preparing, {
				createIdempotencyKey: "create-1",
				targetBinding: secretBearing,
			}),
		).toBeUndefined();
		expect(
			acceptRemoteHmuxAttachReceipt(preparing, {
				createIdempotencyKey: "create-1",
				targetBinding: { ...target, workspaceId: "" },
			}),
		).toBeUndefined();
		expect(() =>
			remoteHmuxStandaloneBinding(
				"session",
				"workspace",
				"local",
				"bridge-nonce",
			),
		).toThrow(/exact remote runtime identity/);
	});

	it("does not switch the pane before an exact attach receipt", () => {
		const preparing = beginRemoteHmuxPaneTransition(
			source,
			"ssh-host-1",
			"create-1",
		);

		expect(preparing).toMatchObject({
			phase: "preparing",
			sourceBinding: source,
		});
		expect(
			acceptRemoteHmuxAttachReceipt(preparing, {
				createIdempotencyKey: "stale-create",
				targetBinding: target,
			}),
		).toBeUndefined();
		expect(
			acceptRemoteHmuxAttachReceipt(preparing, {
				createIdempotencyKey: "create-1",
				targetBinding: { ...target, hostId: "different-host" },
			}),
		).toBeUndefined();
	});

	it("attaches the exact remote binding and keeps the local source for remote exit", () => {
		const attached = acceptRemoteHmuxAttachReceipt(
			beginRemoteHmuxPaneTransition(source, "ssh-host-1", "create-1"),
			{ createIdempotencyKey: "create-1", targetBinding: target },
		);

		expect(attached).toEqual({
			schemaVersion: 1,
			phase: "attached",
			sourceBinding: source,
			targetBinding: target,
			createIdempotencyKey: "create-1",
		});
		expect(isRemoteHmuxPaneTransitionV1(attached)).toBe(true);
		expect(
			isRemoteHmuxPaneTransitionV1({ ...attached, phase: "reconnecting" }),
		).toBe(false);
	});

	it("persists a managed shell as the exact source restored after remote exit", () => {
		const managedSource = hmuxManagedBinding(
			"managed-local",
			"managed-workspace",
			undefined,
			undefined,
			{
				runnerPrincipal: "local",
				runnerInstance: "runner-local",
				channelEpoch: "3",
				hostInstanceId: "host-local",
				terminalEpoch: "terminal-local",
			},
		);
		const attached = acceptRemoteHmuxAttachReceipt(
			beginRemoteHmuxPaneTransition(managedSource, "ssh-host-1", "create-1"),
			{ createIdempotencyKey: "create-1", targetBinding: target },
		);

		expect(attached).toBeDefined();
		expect(isRemoteHmuxPaneTransitionV1(attached)).toBe(true);
		expect(attached?.sourceBinding).toEqual(managedSource);
	});

	it("fails closed on secret-bearing or mismatched persisted transitions", () => {
		const preparing = beginRemoteHmuxPaneTransition(
			source,
			"ssh-host-1",
			"create-1",
		);
		const attached = acceptRemoteHmuxAttachReceipt(preparing, {
			createIdempotencyKey: "create-1",
			targetBinding: target,
		});

		expect(attached).toBeDefined();
		expect(
			isRemoteHmuxPaneTransitionV1({
				...preparing,
				password: "must-never-persist",
			}),
		).toBe(false);
		expect(
			isRemoteHmuxPaneTransitionV1({
				...attached,
				targetBinding: { ...target, authToken: "must-never-persist" },
			}),
		).toBe(false);
	});
});
