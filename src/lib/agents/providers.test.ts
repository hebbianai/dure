import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { beforeEach, describe, expect, it } from "vitest";
import {
  accountProviders,
  accountThroughDureFolderName,
  agentAccount,
	ProviderAccountThroughDureError,
	providerAccountRemoveCmd,
	providerLoginCmd,
	providerDefaultRemoteLoginCmd,
	providerCredentialCapability,
	providerFreshManagedCmd,
  providerFromCommand,
	providerFromLegacyLaunchCommand,
	providerConversationForkStrategy,
	providerRunCmd,
	providerSupportsConversationListing,
	providerSupportsExplicitResume,
  remoteAccountDir,
  remoteLoginCmd,
} from "@/lib/agents/providers";
import { currentLang, setLang } from "@/lib/i18n";
import { useStore } from "@/store";
import { PROVIDER_IDS, PROVIDERS } from "@/lib/agents/providerCatalog";
import { agentFixture } from "@/test/agentFixtures";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import type { AccountProfile, Agent, Provider } from "@/types";

const work: AccountProfile = {
  id: "acc-work",
  provider: "codex",
  name: "work",
  dir: "/Users/me/.dure/accounts/codex-work",
};
const personal: AccountProfile = {
  id: "acc-personal",
  provider: "codex",
  name: "personal",
  dir: "/Users/me/.dure/accounts/codex-personal",
};

function agent(patch: Partial<Agent> = {}): Agent {
  return agentFixture({
    name: "codex",
    worktreePath: "/repo",
    branch: "main",
    sessionKind: "ssh",
    ...patch,
  });
}

beforeEach(() => {
  useStore.setState({
    accounts: [work, personal],
    activeAccounts: { codex: work.id },
    skipPermissions: {},
  });
});

describe("agentAccount", () => {
  it("Codex와 Claude adapter capability는 per-process overlay로 credential만 분리한다", () => {
    expect(providerCredentialCapability("codex")).toEqual({
			credentialSelection: "per_process_credential_overlay",
			stateRoot: "shared_canonical_overlay",
			environmentVariable: "CODEX_HOME",
			injectionMode: "per_process",
			concurrentDifferentCredentials: true,
		});
		expect(providerCredentialCapability("claude")).toEqual({
			credentialSelection: "per_process_credential_overlay",
			stateRoot: "shared_canonical_overlay",
			environmentVariable: "CLAUDE_CONFIG_DIR",
			injectionMode: "per_process",
			concurrentDifferentCredentials: true,
		});
  });

	it("Codex 전역 활성 계정을 에이전트가 따른다 (overlay adapter)", () => {
		expect(agentAccount(agent(), false)).toEqual(work);
  });

  it("Codex pane 계정 선택은 전역 활성 계정을 이긴다", () => {
    expect(
      agentAccount(
        agent({ accountId: personal.id, credentialId: personal.id }),
        false,
      ),
    ).toEqual(personal);
  });

  it("finds the account of a login that goes by its folder's name, but not on a remote backend (#3930)", () => {
    const folder = work.dir.split("/").pop()!;
    const onFolder = agent({ credentialId: folder });
    expect(folder).not.toBe(work.id);
    expect(agentAccount(onFolder, false)).toEqual(work);
    expect(agentAccount(onFolder, true)).toBeUndefined();
  });

  it("committed execution profile은 stale compatibility 계정보다 우선한다", () => {
    expect(
      agentAccount(
        agent({
          accountId: work.id,
          credentialId: work.id,
          executionProfile: {
            kind: "credential_reference",
            reference_id: personal.id,
            credential_generation: "generation-2",
          },
        }),
        false,
      ),
    ).toEqual(personal);
  });

  it("committed provider default은 stale compatibility 계정을 되살리지 않는다", () => {
    expect(
      agentAccount(
        agent({
          accountId: personal.id,
          credentialId: personal.id,
          executionProfile: { kind: "provider_default" },
        }),
        false,
      ),
    ).toBeUndefined();
  });

  it("null은 '기본 계정' 고정 — 전역이 프로필을 가리켜도 따르지 않는다", () => {
    expect(agentAccount(agent({ accountId: null }), false)).toBeUndefined();
  });

  it("지워진 계정을 가리키면 기본 계정으로 떨어진다", () => {
    expect(
      agentAccount(agent({ provider: "claude", accountId: "acc-gone" }), false),
    ).toBeUndefined();
  });
});

describe("providerRunCmd — 원격(SSH)", () => {
  it("계정이 없어도 Codex startup update prompt를 비활성화한다", () => {
    expect(providerRunCmd("codex", {})).toBe(
      "codex -c check_for_update_on_startup=false",
    );
  });

  it("Codex overlay 계정은 원격 thin profile과 canonical SQLite state를 함께 쓴다", () => {
    expect(providerRunCmd("codex", { account: work })).toBe(
      'env CODEX_HOME="$HOME/.dure/accounts/codex-work" CODEX_SQLITE_HOME="$HOME/.codex" codex -c check_for_update_on_startup=false',
    );
  });

	it("Codex canonical 실행은 CODEX_HOME을 덮어쓰지 않고 위험 플래그 위치를 보존한다", () => {
    useStore.setState({ skipPermissions: { codex: true } });
		expect(providerRunCmd("codex", { resume: true })).toBe(
			"codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false resume --last",
    );
  });

	it("Codex conversation id는 credential과 독립이며 canonical home을 유지한다", () => {
		expect(providerRunCmd("codex", { convId: "conv-9" })).toBe(
			"codex -c check_for_update_on_startup=false resume conv-9",
    );
  });

  it("Claude overlay 계정은 원격 thin profile을 process-local로 쓴다", () => {
    const claude: AccountProfile = {
      id: "acc-claude",
      provider: "claude",
      name: "work",
      dir: "/Users/me/.dure/accounts/claude-work",
    };
    expect(providerRunCmd("claude", { resume: true, account: claude })).toBe(
      'env CLAUDE_CONFIG_DIR="$HOME/.dure/accounts/claude-work" claude --continue',
    );
  });
});

describe("exact resume", () => {
	const sessionUuid = "2559c882-de3f-499c-af76-5caac7aa1f07";

	function resume(provider: Provider, conversationId: string): string {
		return providerRunCmd(provider, { convId: conversationId, resume: true });
	}

	it.each(PROVIDER_IDS)("preserves the exact request or refuses %s", (provider) => {
		const conversationId = PROVIDERS[provider].resumeIdPattern ? sessionUuid : "conversation-selected";
		if (PROVIDERS[provider].shutdownDate) {
			expect(() => resume(provider, conversationId)).toThrowError(
				expect.objectContaining({ code: "provider_service_ended" }),
			);
		} else if (PROVIDERS[provider].resumeId) {
			expect(resume(provider, conversationId)).toContain(conversationId);
		} else {
			expect(() => resume(provider, conversationId)).toThrowError(
				expect.objectContaining({ code: "explicit_resume_unsupported", provider }),
			);
		}
	});

	it.each([sessionUuid, "01ARZ3NDEKTSV4RRFFQ69G5FAV"])(
		"selects Auggie session %s instead of continuing the latest",
		(id) => {
			expect(providerRunCmd("auggie", { resume: true })).toBe("auggie --continue");
			expect(resume("auggie", id)).toBe(`auggie --session ${id}`);
		},
	);

	it.each(["2559c882", "01ARZ3NDEKTSV4RRFFQ69G5FA", "session.jsonl", "--continue"])(
		"rejects an inexact Auggie session %s",
		(id) => {
			expect(() => resume("auggie", id)).toThrow("conversation_resume_identity_invalid");
		},
	);

	it.each(["", "   "])("refuses an empty exact identity %j", (conversationId) => {
		expect(() => resume("codex", conversationId)).toThrow(
			"conversation_identity_required",
		);
	});
});

describe("managed fresh command", () => {
	it("uses the fenced permission posture instead of mutable store state", () => {
		useStore.setState({ skipPermissions: { codex: false } });
		expect(providerFreshManagedCmd("codex", "bypass_approvals")).toBe(
			"codex --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false",
		);
		useStore.setState({ skipPermissions: { codex: true } });
		expect(providerFreshManagedCmd("codex", "default")).toBe(
			"codex -c check_for_update_on_startup=false",
		);
	});

	it("검증된 provider 자동승인 플래그를 실행 파일 바로 뒤에 둔다", () => {
		expect(providerFreshManagedCmd("gemini", "bypass_approvals")).toBe(
			"gemini --approval-mode=yolo",
		);
		expect(providerFreshManagedCmd("opencode", "bypass_approvals")).toBe(
			"opencode --auto",
		);
		expect(providerFreshManagedCmd("grok", "bypass_approvals")).toBe(
			"grok --always-approve",
		);
		expect(providerFreshManagedCmd("copilot", "bypass_approvals")).toBe(
			"copilot --allow-all",
		);
		expect(providerFreshManagedCmd("cursor", "bypass_approvals")).toBe(
			"cursor-agent --force",
		);
	});
});

describe("명령을 다 모르는 에이전트", () => {
  it("검증된 provider는 workspace 최신 대화를 공식 명령으로 이어간다", () => {
    expect(providerRunCmd("gemini", { resume: true })).toBe(
      "gemini --resume latest",
    );
    expect(providerRunCmd("opencode", { resume: true })).toBe(
      "opencode --continue",
    );
    expect(providerRunCmd("pi", { resume: true })).toBe("pi --continue");
    expect(providerRunCmd("grok", { resume: true })).toBe("grok --continue");
    expect(providerRunCmd("copilot", { resume: true })).toBe(
      "copilot --continue",
    );
    expect(providerRunCmd("cursor", { resume: true })).toBe(
      "cursor-agent resume",
    );
  });

  it("검증된 provider는 provider-native id로 정확히 재개한다", () => {
    expect(providerRunCmd("gemini", { convId: "gemini-session-1" })).toBe(
      "gemini --resume gemini-session-1",
    );
    expect(providerRunCmd("opencode", { convId: "ses_opencode_1" })).toBe(
      "opencode --session ses_opencode_1",
    );
    expect(providerRunCmd("pi", { convId: "pi-session-1" })).toBe(
      "pi --session pi-session-1",
    );
    expect(providerRunCmd("grok", { convId: "grok-session-1" })).toBe(
      "grok --resume grok-session-1",
    );
    expect(providerRunCmd("copilot", { convId: "copilot-session-1" })).toBe(
      "copilot --resume=copilot-session-1",
    );
    expect(providerRunCmd("cursor", { convId: "cursor-session-1" })).toBe(
      "cursor-agent --resume=cursor-session-1",
    );
  });

  it("Amp 대화 id는 provider-native thread 명령으로 재개한다", () => {
    expect(providerRunCmd("amp", { convId: "conv-1" })).toBe(
      "amp threads continue conv-1",
    );
  });

  it("keeps Cline interactive with the selected approvals on start and resume", () => {
    expect(providerFreshManagedCmd("cline", "default")).toBe("cline --tui --auto-approve=false");
    expect(providerRunCmd("cline", { convId: "session-1" })).toBe(
      "cline --tui --auto-approve=false --id session-1",
    );
    expect(providerRunCmd("cline", { skipPermissions: true })).toBe("cline --tui --auto-approve=true");
  });

  it("asks first by Default where the provider's own default approves on its own", () => {
    // The reviewed adapter's Default words, the same text its launch command
    // line carries, so the app's command and the adapter's plan agree.
    expect(providerRunCmd("antigravity", {})).toBe(
      `agy --settings '{"agentMode":""}'`,
    );
    expect(providerRunCmd("antigravity", { convId: "conversation-1" })).toBe(
      `agy --settings '{"agentMode":""}' --conversation conversation-1`,
    );
    expect(providerRunCmd("qwen-code", {})).toBe("qwen --approval-mode=default");
    useStore.setState({ skipPermissions: { antigravity: true } });
    expect(providerRunCmd("antigravity", {})).toBe(
      "agy --dangerously-skip-permissions",
    );
    expect(providerFreshManagedCmd("antigravity", "default")).toBe(
      `agy --settings '{"agentMode":""}'`,
    );
  });

  it("keeps Charm and Kiro bypasses on the app command only when selected", () => {
    expect(providerRunCmd("charm", {})).toBe("crush");
    expect(providerRunCmd("kiro", {})).toBe("kiro-cli");
    useStore.setState({ skipPermissions: { charm: true, kiro: true } });
    expect(providerRunCmd("charm", {})).toBe("crush --yolo");
    expect(providerRunCmd("charm", { convId: "abc" })).toBe("crush --yolo --session abc");
    expect(providerRunCmd("kiro", {})).toBe("kiro-cli --trust-all-tools");
  });

  it("권한 플래그를 모르는 에이전트는 토글을 켜도 붙이지 않는다", () => {
    useStore.setState({ skipPermissions: { pi: true } });
    expect(providerRunCmd("pi", {})).toBe("pi");
  });

  it("계정 env가 없으면 계정을 넘겨도 디렉터리를 강제하지 않는다", () => {
    const account: AccountProfile = {
      id: "acc-x",
      provider: "gemini",
      name: "work",
      dir: "/Users/me/.dure/accounts/gemini-work",
    };
    expect(providerRunCmd("gemini", { account })).toBe("gemini");
    expect(providerLoginCmd("gemini", account)).toBe("gemini");
  });

  it("계정 UI에는 per-process adapter(alias/overlay) 프로바이더만 올린다", () => {
		expect(accountProviders()).toEqual(["claude", "codex", "kimi", "antigravity"]);
		// Antigravity accounts need Dure's POSIX launcher.
		setDesktopPlatform("windows");
		expect(accountProviders()).toEqual(["claude", "codex", "kimi"]);
  });

	it("keeps Antigravity on its own login on Windows, where Dure's launcher can't run", () => {
		expect(
			providerCredentialCapability("antigravity", "windows").credentialSelection,
		).toBe("runtime_default");
		for (const platform of ["macos", "linux"] as const) {
			expect(providerCredentialCapability("antigravity", platform)).toMatchObject({
				credentialSelection: "legacy_config_directory_alias",
				environmentVariable: "DURE_ANTIGRAVITY_CONFIG_DIR",
			});
		}
		expect(
			providerCredentialCapability("kimi", "windows").credentialSelection,
		).toBe("legacy_config_directory_alias");
	});
});

describe("accounts that reach their provider only through Dure", () => {
	const work: AccountProfile = {
		id: "acc-agy",
		provider: "antigravity",
		name: "Work",
		dir: "/Users/a/.dure/accounts/antigravity-work",
	};

	it("signs in and removes through the backend, never with a shell prefix", () => {
		expect(providerLoginCmd("antigravity", work)).toBe(
			"dure accounts add antigravity --name 'work' --backend local",
		);
		expect(providerAccountRemoveCmd(work)).toBe(
			"dure accounts remove antigravity --account 'antigravity-work' --backend local",
		);
		// The person's own login is signed in as before.
		expect(providerLoginCmd("antigravity")).toBe("agy");
		expect(() => providerRunCmd("antigravity", { account: work })).toThrow(
			ProviderAccountThroughDureError,
		);
		expect(() => remoteLoginCmd(work)).toThrow(ProviderAccountThroughDureError);
		expect(
			providerAccountRemoveCmd({
				...work,
				provider: "codex",
				dir: "/Users/a/.dure/accounts/codex-work",
			}),
		).toBeUndefined();
	});

	it("names a new account's folder as the backend's sign-in takes it", () => {
		expect(accountThroughDureFolderName("Work", [])).toBe("work");
		expect(accountThroughDureFolderName("My Work!", [])).toBe("my-work");
		expect(accountThroughDureFolderName("업무", [])).toBe("account");
		expect(accountThroughDureFolderName("업무", ["account", "account-2"])).toBe(
			"account-3",
		);
		expect(accountThroughDureFolderName("work", ["work"])).toBe("work-2");
	});
});

describe("로컬 명령과 원격 디렉터리", () => {
	it("uses Auggie's auth subcommand for login", () => {
		expect(providerLoginCmd("auggie")).toBe("auggie auth login");
		expect(providerDefaultRemoteLoginCmd("auggie")).toBe("auggie auth login");
	});

	it("reports which providers can resume one exact conversation", () => {
		expect(providerSupportsExplicitResume("codex")).toBe(true);
		expect(providerSupportsExplicitResume("gemini")).toBe(true);
		expect(providerSupportsExplicitResume("opencode")).toBe(true);
		expect(providerSupportsExplicitResume("pi")).toBe(true);
		expect(providerSupportsExplicitResume("grok")).toBe(true);
		expect(providerSupportsExplicitResume("copilot")).toBe(true);
		expect(providerSupportsExplicitResume("cursor")).toBe(true);
	});

	it("대화 picker는 reviewed listing adapter가 있는 provider만 연다", () => {
		expect(providerSupportsConversationListing("claude")).toBe(true);
		expect(providerSupportsConversationListing("codex")).toBe(true);
		expect(providerSupportsConversationListing("gemini")).toBe(true);
		expect(providerSupportsConversationListing("opencode")).toBe(true);
		expect(providerSupportsConversationListing("pi")).toBe(true);
		expect(providerSupportsConversationListing("grok")).toBe(true);
		expect(providerSupportsConversationListing("cursor")).toBe(false);
		expect(providerSupportsConversationListing("copilot")).toBe(false);
	});

	it("exact resume와 cross-worktree fork capability를 구분한다", () => {
		expect(providerConversationForkStrategy("claude")).toBe("copy_and_flag");
		expect(providerConversationForkStrategy("codex")).toBe(
			"native_fork_generated",
		);
		expect(providerConversationForkStrategy("gemini")).toBeUndefined();
		expect(providerConversationForkStrategy("opencode")).toBeUndefined();
		expect(providerConversationForkStrategy("pi")).toBe("native_fork");
		expect(providerConversationForkStrategy("grok")).toBe("native_fork");
		expect(providerRunCmd("codex", { convId: "conv-1", fork: true })).toBe(
			"codex -c check_for_update_on_startup=false -C . fork conv-1",
		);
		const fork = (provider: Provider, forkConversationId?: string) =>
			providerRunCmd(provider, {
				convId: "conv-1",
				fork: true,
				forkConversationId,
			});
		expect(fork("pi", "fork-1")).toBe("pi --fork conv-1 --session-id fork-1");
		expect(fork("grok", "fork-1")).toBe(
			"grok --resume conv-1 --fork-session --session-id fork-1",
		);
		expect(() => fork("pi")).toThrow(/fork_conversation_identity_required/);
		expect(() => fork("gemini")).toThrow(/no reviewed conversation fork adapter/);
	});

	for (const platform of ["macos", "linux"] as const) {
		it(`signs Codex in through Dure on ${platform}, including a quoted folder`, () => {
			setDesktopPlatform(platform);
			const command = `sh -c 'trap "exit 2" INT TERM HUP; for cli in dure "$HOME/.local/bin/dure"; do if "$cli" accounts help 2>/dev/null | grep -Fq "dure accounts login codex"; then exec "$cli" accounts login codex; fi; done; echo "Update Dure to protect the previous login on cancel." >&2; exec codex login'`;
			expect(providerLoginCmd("codex")).toBe(command);
			expect(providerLoginCmd("codex", { ...work, dir: "/Users/Dev's Work/$x" })).toBe(
				`env CODEX_HOME='/Users/Dev'\\''s Work/$x' CODEX_SQLITE_HOME="$HOME/.codex" ${command}`,
			);
		});
	}

	it.skipIf(process.platform === "win32")("uses the installed CLI if PATH is stale and never retries a failed login directly", () => {
		const home = mkdtempSync(join(tmpdir(), "dure pane "));
		try {
			const dir = join(home, "Dev's Work/$x");
			const line = providerLoginCmd("codex", { ...work, dir });
			const run = () => spawnSync("/bin/sh", ["-c", line], {
				env: { HOME: home, DURE_HOME: join(home, ".dure"), HMUX_DISCOVERY_ROOT: join(home, "hmux"), PATH: `${home}:/usr/bin:/bin` },
				encoding: "utf8",
			});
			writeFileSync(join(home, "codex"), '#!/bin/sh\necho "$CODEX_HOME"\n', { mode: 0o700 });
			expect(run().stdout.trim()).toBe(dir);
			writeFileSync(join(home, "dure"), "#!/bin/sh\necho old\n", { mode: 0o700 });
			expect(run().stdout.trim()).toBe(dir);
			writeFileSync(join(home, "dure"), '#!/bin/sh\nkill -HUP "$PPID"\n');
			expect(run()).toMatchObject({ status: 2, stdout: "" });
			writeFileSync(join(home, "dure"), "#!/bin/sh\necho old\n");
			const bin = join(home, ".local/bin");
			mkdirSync(bin, { recursive: true });
			writeFileSync(join(bin, "dure"), `#!/bin/sh
if [ "$*" = "accounts help" ]; then echo "dure accounts login codex"; exit 0; fi
echo "$* $CODEX_HOME"
exit 2
`, { mode: 0o700 });
			expect(run()).toMatchObject({ status: 2, stdout: `accounts login codex ${dir}\n` });
		} finally {
			rmSync(home, { recursive: true, force: true });
		}
	});

	it("keeps cmd expansion out of Windows Codex paths and returns the selected command's status", () => {
		setDesktopPlatform("windows");
		const dir = "C:\\Dev's Work\\%TEMP% & x";
		const script = "$cli = Get-Command dure -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1; if ($cli -and ((& $cli accounts help 2>$null) -match 'dure accounts login codex')) { & $cli accounts login codex } else { [Console]::Error.WriteLine('Update Dure to protect the previous login on cancel.'); $LASTEXITCODE = 2; & (Get-Command codex -CommandType Application | Select-Object -First 1) login }; exit $LASTEXITCODE";
		const decoded = (line: string) => {
			expect(line).toMatch(/^powershell\.exe -NoProfile -EncodedCommand [A-Za-z0-9+/=]+$/);
			return Buffer.from(line.split(" ")[3], "base64").toString("utf16le");
		};
		expect(decoded(providerLoginCmd("codex"))).toBe(script);
		expect(decoded(providerLoginCmd("codex", { ...work, dir }))).toBe(
			`$env:CODEX_HOME = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${btoa(dir)}')); $env:CODEX_SQLITE_HOME = Join-Path $HOME '.codex'; ${script}`,
		);
	});

	it.runIf(process.platform === "win32")("executes the Windows pane after cmd argument escaping and reports the real exit", () => {
		setDesktopPlatform("windows");
		const home = mkdtempSync(join(tmpdir(), "dure cmd "));
		try {
			const dir = join(home, "Dev's Work %TEMP% & x");
			writeFileSync(join(home, "dure.cmd"), '@echo off\r\nif "%2"=="help" (echo dure accounts login codex & exit /b 0)\r\necho %*\r\nset CODEX_HOME\r\nexit /b 7\r\n');
			const system = process.env.SystemRoot || "C:\\Windows";
			const cmd = join(system, "System32", "cmd.exe");
			// Node's default Windows argv escaping quotes the complete last
			// argument and backslash-escapes inner quotes, as ConPTY does.
			const result = spawnSync(cmd, ["/D", "/Q", "/C", providerLoginCmd("codex", { ...work, dir })], {
				cwd: home, encoding: "utf8",
				env: { HOME: home, USERPROFILE: home, DURE_HOME: join(home, ".dure"), HMUX_DISCOVERY_ROOT: join(home, "hmux"),
					SystemRoot: system, ComSpec: cmd, PATHEXT: ".EXE;.CMD", PATH: `${home};${system}\\System32;${system}\\System32\\WindowsPowerShell\\v1.0` },
			});
			expect(result.status).toBe(7);
			expect(result.stdout).toContain("accounts login codex");
			expect(result.stdout).toContain(`CODEX_HOME=${dir}`);
		} finally {
			rmSync(home, { recursive: true, force: true });
		}
	});

	it("Claude/Kimi local login aliases keep the executable after the env prefix", () => {
		const claude: AccountProfile = {
			id: "claude-work",
			provider: "claude",
			name: "work",
			dir: "/tmp/claude-work",
		};
		const kimi: AccountProfile = {
			id: "kimi-work",
			provider: "kimi",
			name: "work",
			dir: "/tmp/kimi-work",
		};
		expect(providerLoginCmd("claude", claude)).toBe(
			"env CLAUDE_CONFIG_DIR='/tmp/claude-work' claude auth login",
		);
		expect(providerLoginCmd("kimi", kimi)).toBe(
			"env KIMI_CODE_HOME='/tmp/kimi-work' kimi login",
		);
  });

  it("원격 디렉터리는 로컬 디렉터리 이름을 그대로 재사용한다", () => {
    expect(remoteAccountDir(work)).toBe(".dure/accounts/codex-work");
  });

	it("uses device authentication in the selected remote Codex profile", () => {
		expect(remoteLoginCmd(work)).toBe(
			`env CODEX_HOME="$HOME/.dure/accounts/codex-work" CODEX_SQLITE_HOME="$HOME/.codex" sh -c 'trap "exit 2" INT TERM HUP; if dure accounts help 2>/dev/null | grep -Fq "dure accounts login codex"; then exec dure accounts login codex --device-auth; else exec codex login --device-auth; fi'`,
		);
		expect(providerDefaultRemoteLoginCmd("codex")).toBe(
			`env -u CODEX_HOME sh -c 'trap "exit 2" INT TERM HUP; if dure accounts help 2>/dev/null | grep -Fq "dure accounts login codex"; then exec dure accounts login codex --device-auth; else exec codex login --device-auth; fi'`,
		);
  });

	it.skipIf(process.platform === "win32")("probes the SSH host's CLI and never retries an interrupted login", () => {
		const home = mkdtempSync(join(tmpdir(), "dure ssh "));
		try {
			const run = (command: string) => spawnSync("/bin/sh", ["-c", command], {
				env: { HOME: home, CODEX_HOME: "inherited", PATH: `${home}:/usr/bin:/bin`,
					DURE_HOME: join(home, ".dure"), HMUX_DISCOVERY_ROOT: join(home, "hmux") },
				encoding: "utf8",
			});
			writeFileSync(join(home, "codex"), '#!/bin/sh\necho raw "$*" "$CODEX_HOME"\n', { mode: 0o700 });
			expect(run(providerDefaultRemoteLoginCmd("codex")).stdout.trim()).toBe("raw login --device-auth");
			writeFileSync(join(home, "dure"), "#!/bin/sh\necho old\n", { mode: 0o700 });
			expect(run(remoteLoginCmd(work)).stdout.trim()).toBe(`raw login --device-auth ${home}/.dure/accounts/codex-work`);
			writeFileSync(join(home, "dure"), '#!/bin/sh\nif [ "$2" = help ]; then echo "dure accounts login codex"; exit 0; fi\necho "$*" "$CODEX_HOME"\nexit 2\n');
			expect(run(remoteLoginCmd(work))).toMatchObject({
				status: 2, stdout: `accounts login codex --device-auth ${home}/.dure/accounts/codex-work\n`,
			});
		} finally {
			rmSync(home, { recursive: true, force: true });
		}
	});

  it("원격 profile slug가 provider 경계를 벗어나면 명령 조립부터 거절한다", () => {
    expect(() =>
      remoteAccountDir({ ...work, dir: "/tmp/claude-work" }),
    ).toThrow(/remote_credential_directory_untrusted/);
  });
});

describe("실행 파일 이름으로 프로바이더 찾기", () => {
  it("데몬이 돌려준 프로세스 이름을 프로바이더로 되돌린다", () => {
    expect(providerFromCommand("claude")).toBe("claude");
    expect(providerFromCommand("codex")).toBe("codex");
    // Antigravity CLI의 실행 파일은 `agy`다 — 화면 문구와 달리 스크롤에도 안 변한다.
    expect(providerFromCommand("agy")).toBe("antigravity");
  });

  it("절대경로로 와도 파일명만 본다", () => {
    expect(providerFromCommand("/Users/me/.local/bin/agy")).toBe("antigravity");
  });

  it("모르는 이름과 빈 값은 null", () => {
    expect(providerFromCommand("zsh")).toBeNull();
    expect(providerFromCommand("")).toBeNull();
    expect(providerFromCommand(null)).toBeNull();
  });

  it("구형 pane에서는 단순 provider 실행만 보수적으로 복구한다", () => {
    expect(providerFromLegacyLaunchCommand("codex --dangerously-bypass")).toBe(
      "codex",
    );
    expect(providerFromLegacyLaunchCommand("/opt/bin/claude --continue")).toBe(
      "claude",
    );
    expect(
      providerFromLegacyLaunchCommand("env CODEX_HOME=/tmp/work codex"),
    ).toBeNull();
    expect(providerFromLegacyLaunchCommand("codex | tee output")).toBeNull();
  });
});

it("refuses local and SSH commands after shutdown, including exact resume and sign-in", () => {
	const previous = currentLang();
	try {
		setLang("en");
		const message = "Codebuff shut down on December 1, 2026. Choose another agent.";
		for (const command of [
			() => providerFreshManagedCmd("codebuff", "default"),
			() => providerRunCmd("codebuff"),
			() => providerRunCmd("codebuff", { convId: "previous" }),
			() => providerLoginCmd("codebuff"),
			() => providerDefaultRemoteLoginCmd("codebuff"),
		]) expect(command).toThrowError(message);
		expect(providerSupportsExplicitResume("codebuff")).toBe(false);
		expect(accountProviders()).not.toContain("codebuff");
	} finally {
		setLang(previous);
	}
});

it("starts Oh My Pi with approvals and resumes by full session ID", () => {
  const convId = "01a2bedc-f0d1-768e-a905-5a8d2e10267e";
  expect(providerRunCmd("oh-my-pi")).toBe("omp --approval-mode=always-ask");
  expect(providerRunCmd("oh-my-pi", { convId })).toBe(
    `omp --approval-mode=always-ask --resume ${convId}`,
  );
  expect(() => providerRunCmd("oh-my-pi", { convId: convId.slice(0, 8) })).toThrow(
    "conversation_resume_identity_invalid",
  );
  expect(providerRunCmd("oh-my-pi", { skipPermissions: true })).toBe("omp --approval-mode=yolo");
  expect(providerRunCmd("oh-my-pi", { convId, skipPermissions: true })).toBe(
    `omp --approval-mode=yolo --resume ${convId}`,
  );
});

it("resumes a complete legacy Oh My Pi snowflake and refuses prefixes and paths", () => {
  const resume = (convId: string) => providerRunCmd("oh-my-pi", { convId });
  const id = "15c6e93bd08a03fc";
  expect(resume(id)).toMatch(/ --resume 15c6e93bd08a03fc$/);
  for (const invalid of [id.slice(0, 15), id + "0", id.toUpperCase(), `sessions/${id}.jsonl`]) {
    expect(() => resume(invalid)).toThrow("conversation_resume_identity_invalid");
  }
});
