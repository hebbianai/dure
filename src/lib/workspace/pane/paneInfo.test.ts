import { describe, expect, it } from "vitest";

import {
	buildPaneInfoModel,
	resolvePaneInfoExecutionLocation,
} from "@/lib/workspace/pane/paneInfo";

describe("buildPaneInfoModel", () => {
	it("projects detailed remote runtime identity without transport or credential data", () => {
		const model = buildPaneInfoModel({
			paneId: "agent:remote",
			component: "agent",
			title: "Remote agent",
			spaceId: "space-1",
			pinned: true,
			executionLocation: { kind: "ssh", target: "build-host" },
			binding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "host-1",
				sessionId: "session-1",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-secret-adjacent",
				commandBridgeNonce: "never-show-this-nonce",
				credentialId: "credential-private",
				credentialProfileDirectory: ".dure/accounts/private",
			},
			sessionMetadata: {
				sessionId: "session-1",
				workspaceId: "workspace-1",
				sessionClass: "managed",
				lifecycle: "ready",
				health: "current_healthy",
				terminalEpoch: "epoch-1",
				outputSeq: "7",
				capabilities: ["terminal_io_v1"],
			},
		});

		const serialized = JSON.stringify(model);
		expect(serialized).toContain('"key":"spaceId","value":"space-1"');
		expect(serialized).not.toContain("desktopId");
		expect(serialized).toContain("session-1");
		expect(serialized).toContain("workspace-1");
		expect(serialized).toContain("build-host");
		expect(serialized).not.toContain("never-show-this-nonce");
		expect(serialized).not.toContain("credential-private");
		expect(serialized).not.toContain("create-secret-adjacent");
		expect(serialized).not.toContain(".dure/accounts/private");
	});
	it.each(["slot", "agent:previous", "term:previous", "launcher:previous"])(
		"reports the actual content in %s",
		(paneId) => {
			for (const [component, kind] of [
				["agent", "agent"],
				["terminal", "terminal"],
				["browser", "browser"],
				["fileviewer", "file"],
				["githubissue", "github"],
			]) {
				const fields = buildPaneInfoModel({
					paneId,
					component,
					title: "Pane",
					pinned: false,
					executionLocation: { kind: "local" },
				}).sections.flatMap((section) => section.fields);
				expect(fields.find((field) => field.key === "paneKind")?.value).toBe(
					kind,
				);
				expect(fields.find((field) => field.key === "paneId")?.value).toBe(
					paneId,
				);
			}
		},
	);
});

describe("resolvePaneInfoExecutionLocation", () => {
	it("lets an SSH Agent's session kind decide before its binding", () => {
		expect(
			resolvePaneInfoExecutionLocation({
				agentProfile: {
					locationOverride: (host) => ({ kind: "ssh", target: host ?? "ssh" }),
				},
				agentSshHostName: "build-mac",
				component: "agent",
				sshHostName: "Other Mac",
			}),
		).toEqual({ kind: "ssh", target: "build-mac" });
	});

	it("names the best host an SSH pane knows, down to the runtime's own word", () => {
		expect(
			resolvePaneInfoExecutionLocation({
				component: "ssh",
				sshHostName: "Build Mac",
				paramsHostId: "host-1",
			}),
		).toEqual({ kind: "ssh", target: "Build Mac" });
		expect(
			resolvePaneInfoExecutionLocation({
				component: "ssh",
				paramsHostId: "host-1",
			}),
		).toEqual({ kind: "ssh", target: "host-1" });
		expect(
			resolvePaneInfoExecutionLocation({ component: "ssh" }),
		).toEqual({ kind: "ssh", target: "ssh" });
	});

	it("reports a local shell and a local Agent as running on this machine", () => {
		expect(
			resolvePaneInfoExecutionLocation({ component: "terminal" }),
		).toEqual({ kind: "local" });
		expect(
			resolvePaneInfoExecutionLocation({
				agentProfile: { locationOverride: () => undefined },
				component: "agent",
			}),
		).toEqual({ kind: "local" });
	});
});
