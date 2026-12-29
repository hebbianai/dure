import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	sshCopyAccount: vi.fn(),
	sshExecOnce: vi.fn(),
	sshPrepareAccountOverlay: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
	sshCopyAccount: mocks.sshCopyAccount,
	hostToOpts: vi.fn((host) => ({ host: host.host, user: host.user })),
	sshExecOnce: mocks.sshExecOnce,
	sshPrepareAccountOverlay: mocks.sshPrepareAccountOverlay,
}));

import {
	preflightRemoteAccountLaunch,
	prepareRemoteAccountLogin,
	shareSignInWithServer,
} from "@/lib/agents/remoteAccountOverlay";
import {
	serverSignInCanCopy,
	serverSignInNeeded,
} from "@/lib/agents/serverSignIn";
import { t } from "@/lib/i18n";
import { type AccountProfile, PROVIDERS, type SshHostConfig } from "@/types";

const host: SshHostConfig = {
	id: "host-1",
	name: "remote",
	host: "example.test",
	port: 22,
	user: "tester",
	auth: "auto",
};

const account: AccountProfile = {
	id: "acc-work",
	provider: "claude",
	name: "work",
	dir: "/Users/test/.dure/accounts/claude-work",
};

beforeEach(() => {
	mocks.sshCopyAccount.mockReset().mockResolvedValue([".credentials.json"]);
	mocks.sshExecOnce.mockReset().mockResolvedValue({
		code: 0,
		stdout: "2.1.212 (Claude Code)",
		stderr: "",
	});
	mocks.sshPrepareAccountOverlay.mockReset().mockResolvedValue({
		remoteDirectory: ".dure/accounts/claude-work",
		credentialPresent: true,
	});
});

describe("remote account launch preflight", () => {
	it("refuses a shutdown provider before running any command on the host", async () => {
		await expect(preflightRemoteAccountLaunch(host, "codebuff", "/srv/repo"))
			.rejects.toMatchObject({ code: "provider_service_ended" });
		expect(mocks.sshExecOnce).not.toHaveBeenCalled();
	});

	/** Run the Host check in a real /bin/sh with a bare PATH. The login shell
	 *  is a stand-in that reads no profile, so the test computer's own
	 *  installs stay out. It resets PATH as a Debian /etc/profile does, so the
	 *  check's own PATH additions must come after login. */
	function checkOnHost(home: string) {
		const shell = join(home, "login-shell");
		writeFileSync(shell, '#!/bin/sh\n[ "$1" = -lc ] || exit 99\nPATH=/usr/bin:/bin exec /bin/sh -c "$2"\n', {
			mode: 0o700,
		});
		mocks.sshExecOnce.mockImplementation(async (_host, command) => {
			const run = spawnSync("/bin/sh", ["-c", command], {
				encoding: "utf8",
				env: { HOME: home, SHELL: shell, PATH: "/usr/bin:/bin" },
			});
			return { code: run.status ?? -1, stdout: run.stdout, stderr: run.stderr };
		});
	}

	it.skipIf(process.platform === "win32")(
		"finds a standalone provider outside the SSH login PATH",
		async () => {
			const home = mkdtempSync(join(tmpdir(), "dure-remote-provider-"));
			try {
				const bin = join(home, ".local/bin");
				mkdirSync(bin, { recursive: true });
				writeFileSync(
					join(bin, "codex"),
					"#!/bin/sh\nprintf 'codex-cli 0.155.1\\n'\n",
					{ mode: 0o700 },
				);
				checkOnHost(home);
				await expect(
					preflightRemoteAccountLaunch(host, "codex", home),
				).resolves.toEqual({ version: "" });
				expect(mocks.sshPrepareAccountOverlay).not.toHaveBeenCalled();
			} finally {
				rmSync(home, { recursive: true, force: true });
			}
		},
	);

	it.skipIf(process.platform === "win32")(
		"names a CLI the Host cannot find, in words, apart from login-shell output",
		async () => {
			const home = mkdtempSync(join(tmpdir(), "dure-remote-provider-"));
			try {
				checkOnHost(home);
				const failure = await preflightRemoteAccountLaunch(
					host,
					"codex",
					home,
				).catch((error: unknown) => error);
				expect(failure).toMatchObject({
					code: "remote_provider_preflight_failed",
					reason: "executable_not_found",
					provider: "codex",
					status: 127,
				});
				expect((failure as Error).message).toBe(
					t("agents.remote.cliNotFound", {
						provider: PROVIDERS.codex.label,
						host: host.name,
						command: "codex",
					}),
				);
				expect(mocks.sshPrepareAccountOverlay).not.toHaveBeenCalled();
			} finally {
				rmSync(home, { recursive: true, force: true });
			}
		},
	);

	it.skipIf(process.platform === "win32")(
		"still names a missing CLI when nvm is there but selects no Node",
		async () => {
			const home = mkdtempSync(join(tmpdir(), "dure-remote-provider-"));
			try {
				mkdirSync(join(home, ".nvm"));
				// nvm with no Node installed: `nvm use` fails without a word.
				writeFileSync(join(home, ".nvm/nvm.sh"), "nvm() { return 3; }\n");
				checkOnHost(home);
				await expect(
					preflightRemoteAccountLaunch(host, "codex", home),
				).rejects.toMatchObject({ reason: "executable_not_found", status: 127 });
			} finally {
				rmSync(home, { recursive: true, force: true });
			}
		},
	);

	it.skipIf(process.platform === "win32")(
		"keeps a missing project folder apart from a missing CLI",
		async () => {
			const home = mkdtempSync(join(tmpdir(), "dure-remote-provider-"));
			try {
				checkOnHost(home);
				const failure = await preflightRemoteAccountLaunch(
					host,
					"codex",
					join(home, "gone"),
				).catch((error: unknown) => error);
				expect(failure).toMatchObject({
					code: "remote_provider_preflight_failed",
					reason: "cwd_unavailable",
					status: 1,
				});
				// The shell's own cd error stays; the check's line does not.
				expect((failure as Error).message).toContain("gone");
				expect((failure as Error).message).not.toContain("dure.remote-preflight");
			} finally {
				rmSync(home, { recursive: true, force: true });
			}
		},
	);

	it("reads a reason only from a whole line the check printed", async () => {
		mocks.sshExecOnce.mockResolvedValue({
			code: 1,
			stdout: "motd: dure.remote-preflight.v1:executable_not_found today\n",
			stderr: "profile failed",
		});
		const failure = await preflightRemoteAccountLaunch(
			host,
			"claude",
			"/srv/repo",
		).catch((error: unknown) => error);
		expect(failure).toMatchObject({
			code: "remote_provider_preflight_failed",
			reason: undefined,
		});
		expect((failure as Error).message).toBe(
			"motd: dure.remote-preflight.v1:executable_not_found today\n\nprofile failed",
		);
	});

	it.each(["claude", "codex"] as const)(
		"provisions the selected %s credential before returning a ready overlay",
		async (provider) => {
			const selected = {
				...account,
				provider,
				dir: `/Users/test/.dure/accounts/${provider}-work`,
			};
			mocks.sshPrepareAccountOverlay.mockRejectedValueOnce(
				"remote_credential_unavailable: remote profile has no credential",
			);
			let finishCopy!: () => void;
			mocks.sshCopyAccount.mockImplementation(
				() =>
					new Promise<void>((resolve) => {
						finishCopy = resolve;
					}),
			);
			const preflight = preflightRemoteAccountLaunch(
				host,
				provider,
				"/srv/repo",
				selected,
			);
			const result = preflight.then(
				(value) => ({ value }),
				(error) => ({ error }),
			);
			await vi.waitFor(() =>
				expect(mocks.sshCopyAccount).toHaveBeenCalledOnce(),
			);
			expect(mocks.sshCopyAccount).toHaveBeenCalledWith(
				{ host: "example.test", user: "tester" },
				provider,
				selected.dir,
				`.dure/accounts/${provider}-work`,
				false,
			);
			expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledOnce();
			finishCopy();
			expect(await result).toMatchObject({
				value: { overlay: { credentialPresent: true } },
			});
			expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledTimes(2);
			expect(mocks.sshPrepareAccountOverlay).toHaveBeenLastCalledWith(
				{ host: "example.test", user: "tester" },
				provider,
				`.dure/accounts/${provider}-work`,
				true,
			);
		},
	);

	it.each([
		[undefined, { remoteProfileDirectory: ".dure/accounts/claude-work" }],
		[account, { remoteProfileDirectory: ".dure/accounts/claude-other" }],
		[
			{ ...account, provider: "codex" as const },
			{ remoteProfileDirectory: ".dure/accounts/claude-work" },
		],
		[account, { requireCredential: false }],
	])(
		"never copies without an exact selected launch profile (%s, %s)",
		async (selected, options) => {
			const failure = new Error("remote_credential_unavailable: missing");
			mocks.sshPrepareAccountOverlay.mockRejectedValue(failure);
			await expect(
				preflightRemoteAccountLaunch(
					host,
					"claude",
					"/srv/repo",
					selected,
					options,
				),
			).rejects.toBe(failure);
			expect(mocks.sshCopyAccount).not.toHaveBeenCalled();
		},
	);

	it("preserves unrelated preparation errors without copying", async () => {
		const failure = new Error(
			"remote_credential_directory_untrusted: unsafe profile",
		);
		mocks.sshPrepareAccountOverlay.mockRejectedValue(failure);
		await expect(
			preflightRemoteAccountLaunch(host, "claude", "/srv/repo", account),
		).rejects.toBe(failure);
		expect(mocks.sshCopyAccount).not.toHaveBeenCalled();
	});

	it("leaves only signing in on the server when this computer has no sign-in to copy", async () => {
		mocks.sshPrepareAccountOverlay.mockRejectedValue({
			code: "remote_credential_unavailable",
		});
		mocks.sshCopyAccount.mockRejectedValue(
			"credential_transfer_unavailable: open Claude credential: No such file",
		);
		const refusal = await preflightRemoteAccountLaunch(
			host,
			"claude",
			"/srv/repo",
			account,
		).catch((error: unknown) => error);
		expect(serverSignInNeeded(refusal)).toBe(
			t("agents.serverSignIn.refusedNothingToCopy", {
				account: "work",
				host: "remote",
			}),
		);
		expect(serverSignInCanCopy(refusal)).toBe(false);
	});

	it("preserves transfer failures without declaring the remote credential ready", async () => {
		mocks.sshPrepareAccountOverlay.mockRejectedValueOnce({
			code: "remote_credential_unavailable",
		});
		const failure = new Error(
			"credential_file_untrusted: the local credential is a link",
		);
		mocks.sshCopyAccount.mockRejectedValue(failure);
		await expect(
			preflightRemoteAccountLaunch(host, "claude", "/srv/repo", account),
		).rejects.toBe(failure);
		expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledOnce();
	});
	it.each(["codex", "claude"] as const)(
		"allows remote default-account %s without version diagnostics",
		async (provider) => {
			mocks.sshExecOnce.mockImplementation(async (_host, command: string) => ({
				code: command.includes("--version") ? 1 : 0,
				stdout: "",
				stderr: "",
			}));
			await expect(
				preflightRemoteAccountLaunch(host, provider, "/srv/repo"),
			).resolves.toEqual({ version: "" });
			expect(mocks.sshPrepareAccountOverlay).not.toHaveBeenCalled();
			expect(mocks.sshCopyAccount).not.toHaveBeenCalled();
		},
	);

	it("prepares remote Codex credentials without requiring a version command", async () => {
		mocks.sshExecOnce.mockImplementation(async (_host, command: string) => ({
			code: command.includes("--version") ? 1 : 0,
			stdout: "",
			stderr: "",
		}));
		const codex = {
			...account,
			provider: "codex" as const,
			dir: "/Users/test/.dure/accounts/codex-work",
		};
		await expect(
			preflightRemoteAccountLaunch(host, "codex", "/srv/repo", codex),
		).resolves.toMatchObject({ overlay: { credentialPresent: true } });
		expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledOnce();
		expect(mocks.sshCopyAccount).not.toHaveBeenCalled();
	});

	it("prepares login in the same profile without requiring or copying a credential", async () => {
		mocks.sshPrepareAccountOverlay.mockResolvedValue({
			credentialPresent: false,
		});
		await expect(
			prepareRemoteAccountLogin({ host, account, cwd: "/srv/repo" }),
		).resolves.toEqual({
			commandLine:
				'env CLAUDE_CONFIG_DIR="$HOME/.dure/accounts/claude-work" claude auth login',
			signedIn: false,
		});
		expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledWith(
			{ host: "example.test", user: "tester" },
			"claude",
			".dure/accounts/claude-work",
			false,
		);
		expect(mocks.sshCopyAccount).not.toHaveBeenCalled();
	});

	it("preserves a failed login preparation without starting a provider", async () => {
		const failure = new Error(
			"remote_credential_directory_untrusted: unsafe profile",
		);
		mocks.sshPrepareAccountOverlay.mockRejectedValue(failure);
		await expect(
			prepareRemoteAccountLogin({ host, account, cwd: "/srv/repo" }),
		).rejects.toBe(failure);
	});

	it("refuses a start that would copy a sign-in that renews itself, naming the account and the server", async () => {
		mocks.sshPrepareAccountOverlay.mockRejectedValue(
			"remote_credential_unavailable: remote profile has no credential",
		);
		mocks.sshCopyAccount.mockRejectedValue(
			"remote_credential_copy_needs_choice: this sign-in renews itself, so copying it needs the person's choice",
		);
		const refusal = await preflightRemoteAccountLaunch(
			host,
			"claude",
			"/srv/repo",
			account,
		).catch((error: unknown) => error);
		const sentence = t("agents.serverSignIn.refused", {
			account: "work",
			host: "remote",
		});
		expect(serverSignInNeeded(refusal)).toBe(sentence);
		// A pane and a receipt keep only its text.
		expect(serverSignInNeeded((refusal as Error).message)).toBe(sentence);
		expect(serverSignInNeeded(String(refusal))).toBe(sentence);
		expect(serverSignInCanCopy(refusal)).toBe(true);
		expect(mocks.sshCopyAccount.mock.lastCall?.[4]).toBe(false);
		// The server was not reported ready.
		expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledOnce();
	});

	it("shares this computer's sign-in once the person chose it", async () => {
		mocks.sshPrepareAccountOverlay.mockRejectedValueOnce(
			"remote_credential_unavailable: remote profile has no credential",
		);
		await shareSignInWithServer({ host, account, cwd: "/srv/repo" });
		expect(mocks.sshCopyAccount).toHaveBeenCalledExactlyOnceWith(
			{ host: "example.test", user: "tester" },
			"claude",
			account.dir,
			".dure/accounts/claude-work",
			true,
		);
	});

	it("does not replace a sign-in the server got meanwhile", async () => {
		await shareSignInWithServer({ host, account, cwd: "/srv/repo" });
		expect(mocks.sshCopyAccount).not.toHaveBeenCalled();
	});

	it.each([
		"remote_credential_unavailable: remote profile has no credential",
		"Permission denied (publickey)",
		null,
	])("asks for a server sign-in only after that refusal (%s)", (failure) => {
		expect(serverSignInNeeded(failure)).toBeUndefined();
	});

	it("checks the provider/version before provisioning the reviewed overlay", async () => {
		const receipt = await preflightRemoteAccountLaunch(
			host,
			"claude",
			"/srv/repo",
			account,
			{ requireCredential: true },
		);

		expect(receipt.overlay?.credentialPresent).toBe(true);
		expect(mocks.sshExecOnce.mock.invocationCallOrder[0]).toBeLessThan(
			mocks.sshPrepareAccountOverlay.mock.invocationCallOrder[0],
		);
		expect(mocks.sshExecOnce.mock.calls[0][1]).toContain(
			"cd '\\''/srv/repo'\\''",
		);
		expect(mocks.sshExecOnce.mock.calls[0][1]).toContain('"$remote_shell" -lc');
		expect(mocks.sshExecOnce.mock.calls[0][1]).not.toContain(" -lic ");
		expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledWith(
			{ host: "example.test", user: "tester" },
			"claude",
			".dure/accounts/claude-work",
			true,
		);
	});

	it("refuses an unreviewed Claude version before any remote mutation", async () => {
		mocks.sshExecOnce.mockResolvedValue({
			code: 0,
			stdout: "2.1.100 (Claude Code)",
			stderr: "",
		});

		await expect(
			preflightRemoteAccountLaunch(host, "claude", "/srv/repo", account),
		).rejects.toMatchObject({ code: "credential_overlay_version_unsupported" });
		expect(mocks.sshPrepareAccountOverlay).not.toHaveBeenCalled();
	});

	it("preflights an already-bound remote profile without a local account entry", async () => {
		await preflightRemoteAccountLaunch(host, "claude", "/srv/repo", undefined, {
			requireCredential: true,
			remoteProfileDirectory: ".dure/accounts/claude-work",
		});

		expect(mocks.sshPrepareAccountOverlay).toHaveBeenCalledWith(
			{ host: "example.test", user: "tester" },
			"claude",
			".dure/accounts/claude-work",
			true,
		);
	});

	it("does not provision when the remote provider probe fails", async () => {
		mocks.sshExecOnce.mockResolvedValue({
			code: 127,
			stdout: "",
			stderr: "claude: command not found",
		});

		await expect(
			preflightRemoteAccountLaunch(host, "claude", "/srv/repo", account),
		).rejects.toMatchObject({ code: "remote_provider_preflight_failed" });
		expect(mocks.sshPrepareAccountOverlay).not.toHaveBeenCalled();
	});

});
