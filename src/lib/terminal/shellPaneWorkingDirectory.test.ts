import { describe, expect, it } from "vitest";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { projectShellPaneWorkingDirectory } from "./shellPaneWorkingDirectory";

const managedShell = hmuxManagedBinding("shell-1", "dure-local-shells-v1");
const standaloneShell = hmuxStandaloneBinding("shell-1", "workspace-1");

describe("the folder a shell pane saves", () => {
	it.each([
		["managed", managedShell],
		["standalone", standaloneShell],
	])("follows a %s shell the pane shows", (_class, binding) => {
		const opened = { sessionId: "shell-1", binding, cwd: "/repo" };
		expect(
			projectShellPaneWorkingDirectory(opened, binding, "/repo"),
		).toBeUndefined();
		const moved = projectShellPaneWorkingDirectory(opened, binding, "/repo/src");
		expect(moved).toEqual({ ...opened, cwd: "/repo/src", launchCwd: "/repo" });
		expect(
			projectShellPaneWorkingDirectory(moved ?? {}, binding, "/repo/docs"),
		).toEqual({ ...opened, cwd: "/repo/docs", launchCwd: "/repo" });
	});

	it("ignores a shell the pane no longer shows", () => {
		const current = { sessionId: "shell-1", binding: managedShell, cwd: "/repo" };
		for (const attached of [
			hmuxManagedBinding("shell-0", "dure-local-shells-v1"),
			standaloneShell,
		]) {
			expect(
				projectShellPaneWorkingDirectory(current, attached, "/other"),
			).toBeUndefined();
		}
	});

	it("ignores a managed agent's session and a remote shell", () => {
		for (const binding of [
			hmuxManagedBinding("agent-1", "project-1"),
			remoteHmuxStandaloneBinding("shell-1", "workspace-1", "host-1", "nonce"),
		]) {
			expect(
				projectShellPaneWorkingDirectory(
					{ sessionId: binding.sessionId, binding },
					binding,
					"/repo",
				),
			).toBeUndefined();
		}
	});
});
