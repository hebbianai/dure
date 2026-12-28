// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { openStartSignIn } from "./startSignIn";

const { refresh, identity, shell } = vi.hoisted(() => ({ refresh: vi.fn(), identity: vi.fn(), shell: vi.fn() }));
vi.mock("@/lib/agents/backendLoginRegistry", () => ({ refreshBackendLogins: refresh }));
vi.mock("@/lib/agents/loginIdentity", () => ({ rereadLoginIdentity: identity }));
vi.mock("@/lib/ipc", () => ({ antigravitySetupCommand: async () => null }));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({ createHmuxStandaloneShellSession: shell }));

it("reads the selected login again when its setup command cannot be prepared", async () => {
	await expect(openStartSignIn({ kind: "antigravity_setup", directory: "/work" })).rejects.toThrow();
	expect(shell).not.toHaveBeenCalled();
	expect(refresh).toHaveBeenCalledExactlyOnceWith("local", "antigravity");
	expect(identity).toHaveBeenCalledExactlyOnceWith("antigravity", "/work");
});
