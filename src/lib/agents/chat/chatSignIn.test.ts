import { expect, it } from "vitest";
import { agentSignIn } from "@/lib/agents/chat/agentSignIn";
import { chatSignIn, chatSignInLabel, signInTitle } from "@/lib/agents/chat/chatSignIn";
import { providerDefaultRemoteLoginCmd, providerLoginCmd } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import type { AccountProfile, SshHostConfig } from "@/types";

const account: AccountProfile = {
	id: "account-a",
	provider: "claude",
	name: "Work",
	dir: "/home/user/.dure/accounts/claude-work",
};
const host = {
	id: "host-1",
	name: "build-box",
	host: "build-box",
	port: 22,
} as SshHostConfig;
const remote = {
	host,
	backendProfileId: "backend-1",
	loginDirectory: "claude-work",
};

it("signs in on this computer as before for an agent that runs here", () => {
	expect(
		chatSignIn({
			provider: "claude",
			referenceId: account.id,
			localAccount: account,
		}),
	).toEqual({ kind: "command", command: providerLoginCmd("claude", account) });
	expect(
		chatSignIn({
			provider: "claude",
			referenceId: undefined,
			localAccount: undefined,
		}),
	).toEqual({ kind: "command", command: "claude auth login" });
});

it("never signs the default login in for an account this app no longer lists", () => {
	expect(
		chatSignIn({
			provider: "claude",
			referenceId: "removed-account",
			localAccount: undefined,
		}),
	).toBeUndefined();
});

it("signs a remote login in again in its own folder, in the dialog of its backend", () => {
	expect(
		chatSignIn({
			provider: "claude",
			referenceId: "claude-work",
			localAccount: undefined,
			remote,
		}),
	).toEqual({
		kind: "backend",
		directory: "claude-work",
	});
});

it("signs a host's default login in on that host, with a code where a browser can't open", () => {
	const signIn = (provider: "claude" | "codex") =>
		chatSignIn({
			provider,
			referenceId: undefined,
			localAccount: undefined,
			remote: { ...remote, loginDirectory: undefined },
		});
	expect(signIn("claude")).toEqual({
		kind: "host_terminal",
		host,
		commandLine: "env -u CLAUDE_CONFIG_DIR claude auth login",
	});
	expect(signIn("codex")).toEqual({
		kind: "host_terminal",
		host,
		commandLine: providerDefaultRemoteLoginCmd("codex"),
	});
});

it.each([
	["no ID names its folder", { ...remote, loginDirectory: undefined }],
	["its backend can't take its name", { ...remote, loginDirectory: "claude-Work" }],
	["its backend is unknown", { ...remote, backendProfileId: undefined }],
])("offers no sign-in rather than another login's when %s", (_, where) => {
	expect(
		chatSignIn({
			provider: "claude",
			referenceId: "5f0c",
			localAccount: undefined,
			remote: where,
		}),
	).toBeUndefined();
});

it("offers no default sign-in on a host this app doesn't know", () => {
	expect(
		chatSignIn({
			provider: "claude",
			referenceId: undefined,
			localAccount: undefined,
			remote: { ...remote, host: undefined },
		}),
	).toBeUndefined();
});

it("names the account, its provider for the default login, and another computer", () => {
	expect(chatSignInLabel("claude", account, undefined)).toBe(
		t("agents.chat.recovery.signInTo", { account: "Work" }),
	);
	expect(chatSignInLabel("claude", undefined, "build-box")).toBe(
		t("agents.chat.recovery.signInToOn", {
			account: "Claude Code",
			host: "build-box",
		}),
	);
});

it("names the login an agent's dialog signs in, on its server", () => {
	const agent = agentFixture({ id: "agent-a", provider: "claude", credentialId: "claude-work" });
	const logins = {
		current: (id: string | undefined) => (id ? { id, name: "Work" } : undefined),
		localAccount: () => undefined,
		backend: { profileId: "backend-1", loginDirectory: () => "claude-work" },
	};
	expect(agentSignIn(agent, logins, { host })).toMatchObject({
		action: { kind: "backend", directory: "claude-work" },
		login: { profileId: "backend-1", provider: "claude", server: "build-box", account: "Work" },
	});
	// Its default login has no folder there: a terminal on the Host signs it in.
	const usual = agentSignIn({ ...agent, credentialId: undefined }, logins, { host });
	expect(usual?.action.kind).toBe("host_terminal");
	expect(usual).not.toHaveProperty("login");
});

it("calls a sign-in by its provider and login, and by its computer when that is another one", () => {
	const title = (name: string) => t("common.loginWithName", { provider: "Claude Code", name });
	expect(signInTitle("claude", "Work")).toBe(title("Work"));
	expect(signInTitle("claude", undefined)).toBe(title(t("common.default")));
	expect(signInTitle("claude", "Work", "build-box")).toBe(`${title("Work")} · build-box`);
});
