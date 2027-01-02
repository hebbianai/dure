import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  migratePersistedState,
  normalizePersistedState,
  persistedSlice,
} from "@/lib/persistence/persistedAppState";
import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import { DEFAULT_TERMINAL_LINE_HEIGHT } from "@/lib/terminal/renderer/terminalFont";
import { setDesktopPlatform } from "@/test/desktopPlatform";

describe("resource monitor preference", () => {
  it.each([
    [{}, false],
    [{ showResourceMonitor: true }, true],
    [{ showResourceMonitor: false }, false],
  ] as const)("defaults missing settings off and preserves saved choices: %o", (uiPrefs, expected) => {
    const restored = normalizePersistedState({ uiPrefs });
    expect(restored.uiPrefs.showResourceMonitor).toBe(expected);
    expect(persistedSlice(restored).uiPrefs.showResourceMonitor).toBe(expected);
  });
});

describe("rail view marks (#2847, #4620)", () => {
  it("start empty at v2 on a new install and stay empty once saved", () => {
    const fresh = normalizePersistedState(undefined);
    expect(fresh.uiPrefs.railViews).toEqual({});
    expect(fresh.uiPrefs.railViewsVersion).toBe(2);
    const reloaded = normalizePersistedState(persistedSlice(fresh));
    expect(reloaded.uiPrefs.railViews).toEqual({});
    expect(reloaded.uiPrefs.railViewsVersion).toBe(2);
  });

  it("clears legacy auto-shown marks once on upgrade while keeping hidden marks and subsequent explicit pins", () => {
    const legacyPreMarks = normalizePersistedState({ uiPrefs: { theme: "light" } });
    expect(legacyPreMarks.uiPrefs.railViews).toEqual({});
    expect(legacyPreMarks.uiPrefs.railViewsVersion).toBe(2);

    const legacyV1 = normalizePersistedState({
      uiPrefs: {
        railViews: {
          work: "shown",
          spaces: "shown",
          recovery: "shown",
          ssh: "shown",
          extension: "hidden",
          files: "hidden",
        },
      },
    });
    expect(legacyV1.uiPrefs.railViews).toEqual({ files: "hidden" });
    expect(legacyV1.uiPrefs.railViewsVersion).toBe(2);

    // Explicit pins saved after upgrading to v2 persist across reloads,
    // while retired ssh/recovery/extension marks are dropped.
    const saved = persistedSlice({
      ...legacyV1,
      uiPrefs: {
        ...legacyV1.uiPrefs,
        railViews: {
          files: "hidden",
          spaces: "shown",
          ssh: "shown",
          recovery: "hidden",
          extension: "shown",
        },
      },
    });
    expect(normalizePersistedState(saved).uiPrefs.railViews).toEqual({
      files: "hidden",
      spaces: "shown",
    });
  });
});

describe("kept port forwards", () => {
  const host = {
    id: "dev", name: "dev", host: "192.0.2.10", port: 22, user: "me", auth: "key",
    registrationGeneration: "g1",
  };
  const web = { hostId: "dev", hostGeneration: "g1", remotePort: 3000, remoteAddress: "127.0.0.1" };

  it("come back for a Host saved as it was, and not for one removed or saved again", () => {
    const restored = normalizePersistedState({
      sshHosts: [host],
      savedPortForwards: {
        "dev:3000": web,
        "dev:8000": { ...web, remotePort: 8000, hostGeneration: "g0" },
        "removed:3000": { ...web, hostId: "removed" },
      },
    });
    expect(restored.savedPortForwards).toEqual({ "dev:3000": web });
    expect(persistedSlice(restored).savedPortForwards).toEqual({ "dev:3000": web });
  });

  it("are none in state saved before they were kept", () => {
    expect(normalizePersistedState({ sshHosts: [host] }).savedPortForwards).toEqual({});
  });
});

describe("saved language", () => {
  it.each([
    {},
    { language: null },
    { language: "" },
    { language: "de" },
    { language: "constructor" },
    { language: 3 },
    { language: ["ko"] },
    { language: { id: "pt" } },
  ])("reads %j, which holds no language of the app, as nothing chosen", (saved) => {
    expect(normalizePersistedState(saved).language).toBe("system");
  });
});

describe("saved quick message shortcut (#3098)", () => {
  it("keeps the key across a restart", () => {
    const saved = persistedSlice(normalizePersistedState({ quickMessageShortcut: "Control+Alt+KeyK" }));
    expect(saved.quickMessageShortcut).toBe("Control+Alt+KeyK");
    expect(normalizePersistedState(saved).quickMessageShortcut).toBe("Control+Alt+KeyK");
  });

  it.each([
    {},
    { quickMessageShortcut: null },
    { quickMessageShortcut: "" },
    { quickMessageShortcut: "Shift+KeyK" },
    { quickMessageShortcut: "Control+K" },
    { quickMessageShortcut: 3 },
    { quickMessageShortcut: ["Control+KeyK"] },
  ])("reads %j, which holds no key the app writes, as none", (saved) => {
    expect(normalizePersistedState(saved).quickMessageShortcut).toBeNull();
  });

  it("reads as none a key this desktop's recorder never writes", () => {
    // Tests start on Linux, where X11 holds Quote as a keysym no key types.
    expect(normalizePersistedState({ quickMessageShortcut: "Control+Quote" }).quickMessageShortcut).toBeNull();
    expect(normalizePersistedState({ quickMessageShortcut: "Control+Numpad1" }).quickMessageShortcut).toBeNull();
    setDesktopPlatform("macos");
    expect(normalizePersistedState({ quickMessageShortcut: "Control+Quote" }).quickMessageShortcut).toBe("Control+Quote");
    expect(normalizePersistedState({ quickMessageShortcut: "Super+Numpad1" }).quickMessageShortcut).toBeNull();
  });
});

describe("migratePersistedState — v6 Space 저장 모델", () => {
  it("legacy Desktop 저장분을 같은 identity의 canonical Space 저장분으로 옮긴다", () => {
    const persisted = migratePersistedState(
      {
        desktops: [
          { id: "desk-main", name: "Main" },
          {
            id: "desk-popout",
            name: "Popout",
            kind: "popout",
            originDesktopId: "desk-main",
            returnLayout: { orientation: "horizontal" },
          },
        ],
        desktopVisits: { "desk-main": 11, "desk-popout": 22 },
        layouts: { "desk-main": { panels: ["pane-1"] } },
        pinnedPanes: { "desk-main:pane-1": true },
      },
      5,
    );

    expect(persisted.spaces).toEqual([
      { id: "desk-main", name: "Main" },
      {
        id: "desk-popout",
        name: "Popout",
        kind: "popout",
        originSpaceId: "desk-main",
        returnLayout: { orientation: "horizontal" },
      },
    ]);
    expect(persisted.spaceVisits).toEqual({ "desk-main": 11, "desk-popout": 22 });
    expect(persisted.layouts).toEqual({ "desk-main": { panels: ["pane-1"] } });
    expect(persisted.pinnedPanes).toEqual({ "desk-main:pane-1": true });
    expect("desktops" in persisted).toBe(false);
    expect("desktopVisits" in persisted).toBe(false);

    const runtime = normalizePersistedState(persisted);
    expect(runtime.spaces[1]).toMatchObject({
      id: "desk-popout",
      originSpaceId: "desk-main",
      returnLayout: { orientation: "horizontal" },
    });
    expect(runtime.layouts).toEqual({ "desk-main": { panels: ["pane-1"] } });
    expect(runtime.pinnedPanes).toEqual({ "desk-main:pane-1": true });
  });

  it("canonical 키가 있으면 mixed legacy 복사본보다 우선한다", () => {
    const runtime = normalizePersistedState({
      spaces: [{ id: "space-canonical", name: "Canonical" }],
      desktops: [{ id: "desk-stale", name: "Stale" }],
      spaceVisits: { "space-canonical": 7 },
      desktopVisits: { "desk-stale": 99 },
    });

    expect(runtime.spaces).toEqual([{ id: "space-canonical", name: "Canonical" }]);
    expect(runtime.spaceVisits).toEqual({ "space-canonical": 7 });
  });

  it("adds a Space for the main window when only popout Spaces were saved", () => {
    const popout = {
      id: "desk-popout",
      name: "chat-a",
      kind: "popout" as const,
      originSpaceId: "desk-gone",
    };
    const runtime = normalizePersistedState({ spaces: [popout] });

    expect(runtime.spaces).toEqual([popout, { id: "desk-1", name: "Main" }]);
  });

  it("손상된 canonical 키가 있으면 stale legacy authority로 되돌아가지 않는다", () => {
    const runtime = normalizePersistedState({
      spaces: "corrupt",
      desktops: [{ id: "desk-stale", name: "Stale" }],
    });

    expect(runtime.spaces).toHaveLength(1);
    expect(runtime.spaces[0].id).not.toBe("desk-stale");
  });

  it("writer는 canonical Space runtime state에서 legacy 키를 다시 내보내지 않는다", () => {
    const runtime = normalizePersistedState({
      desktops: [{ id: "desk-main", name: "Main" }],
      desktopVisits: { "desk-main": 3 },
    });
    const persisted = persistedSlice(runtime);

    expect(persisted.spaces).toEqual([{ id: "desk-main", name: "Main" }]);
    expect(persisted.spaceVisits).toEqual({ "desk-main": 3 });
    expect("desktops" in persisted).toBe(false);
    expect("desktopVisits" in persisted).toBe(false);

    const repeated = persistedSlice(runtime);
    expect(repeated.spaces).toBe(persisted.spaces);
    expect(repeated.spaceVisits).toBe(persisted.spaceVisits);
  });
});

describe("legacy provider permission authority migration", () => {
  it("retains localStorage input until receipt and omits it after projection", () => {
    const hydrated = normalizePersistedState({
      skipPermissions: { codex: true, claude: false, untrusted: true },
    });
    expect(hydrated.legacySkipPermissions).toEqual({
      codex: true,
      claude: false,
    });
    expect(persistedSlice(hydrated).skipPermissions).toEqual({
      codex: true,
      claude: false,
    });

    const confirmed = persistedSlice({
      ...hydrated,
      skipPermissions: { codex: false },
      legacySkipPermissions: undefined,
    });
    expect("skipPermissions" in confirmed).toBe(false);
  });

  it("does not recreate legacy authority after a restart", () => {
    const restarted = normalizePersistedState(
      persistedSlice(normalizePersistedState({})),
    );
    expect(restarted.legacySkipPermissions).toBeUndefined();
    expect(restarted.skipPermissions).toEqual({});
  });
});

describe("migratePersistedState — retired interface preference", () => {
  it("keeps update prompts and tab order independent of the retired preference", () => {
    const ask = { sessionId: "s1", version: "0.2.150" };
    const asked = { a: ask, b: "s1" };
    expect(normalizePersistedState({ uiPrefs: { agentUpdateAsks: asked } }).uiPrefs.agentUpdateAsks).toEqual({ a: ask });
    expect(normalizePersistedState({ uiPrefs: { agentUpdateAsks: {} } }).uiPrefs).not.toHaveProperty("agentUpdateAsks");
    const state = migratePersistedState({ uiPrefs: { tabOrder: "manual" } }, 7);
    expect(state.uiPrefs.tabOrder).toBe("manual");
  });

  it.each([1, 7, 8, 10, 11, 12])("ignores old mode choices from v%i and preserves other preferences", (version) => {
    const saved = { showResourceMonitor: true, agentFinalResponseOnly: true, hiddenToolbarControls: ["project-move", "launch-model"] };
    const expected = migratePersistedState({ uiPrefs: saved }, version).uiPrefs;
    expect(expected).toMatchObject(saved);
    expect(expected).not.toHaveProperty("interfaceMode");
    for (const interfaceMode of ["basic", "pro", "unknown"]) {
      expect(migratePersistedState({ uiPrefs: { ...saved, interfaceMode } }, version).uiPrefs).toEqual(expected);
      expect(normalizePersistedState({ uiPrefs: { ...saved, interfaceMode } }).uiPrefs).not.toHaveProperty("interfaceMode");
    }
  });

  it("confines the old interface choice to the pre-v11 migration", () => {
    const root = join(process.cwd(), "src");
    for (const file of readdirSync(root, { recursive: true, encoding: "utf8" })) {
      if (!/\.[cm]?[jt]sx?$/.test(file) || file === join("lib", "persistence", "persistedAppState.test.ts")) continue;
      const lines = readFileSync(join(root, file), "utf8").split("\n")
        .filter(line => /interfaceMode|VITE_DURE_INTERFACE_MODE_POLICY/i.test(line));
      expect(lines, file).toHaveLength(file === join("lib", "persistence", "persistedAppState.ts") ? 1 : 0);
    }
  });
});

describe("migratePersistedState — v11 default Agent pane", () => {
  it("moves the former stored Terminal default to Chat", () => {
    for (const uiPrefs of [{ defaultAgentPane: "terminal" }, { interfaceMode: "basic", defaultAgentPane: "terminal" }]) {
      expect(migratePersistedState({ uiPrefs }, 10).uiPrefs.defaultAgentPane).toBe("chat");
    }
    expect(migratePersistedState({ uiPrefs: { defaultAgentPane: "terminal" } }, 1).uiPrefs.defaultAgentPane)
      .toBe("chat");
  });

  it("keeps a Terminal choice the Beta interface showed and a stored Chat choice", () => {
    expect(
      migratePersistedState({ uiPrefs: { interfaceMode: "pro", defaultAgentPane: "terminal" } }, 10).uiPrefs
        .defaultAgentPane,
    ).toBe("terminal");
    expect(migratePersistedState({ uiPrefs: { defaultAgentPane: "chat" } }, 10).uiPrefs.defaultAgentPane)
      .toBe("chat");
  });

  it("uses Chat for state without a stored pane and leaves a v11 Terminal choice alone", () => {
    expect(migratePersistedState({ uiPrefs: {} }, 10).uiPrefs.defaultAgentPane).toBe("chat");
    expect(migratePersistedState({}, 10).uiPrefs.defaultAgentPane).toBe("chat");
    expect(migratePersistedState({ uiPrefs: { defaultAgentPane: "terminal" } }, 11).uiPrefs.defaultAgentPane)
      .toBe("terminal");
  });
});

describe("migratePersistedState — v4 탭 순서", () => {
  it("저장된 'recent'를 manual로 내린다", () => {
    // 리뷰 지적: 기본값만 바꾸면 uiPrefs를 통째로 저장하는 기존 설치에는
    // 도달하지 않아, 배선과 동시에 모든 사용자의 탭이 재정렬된다.
    const state = migratePersistedState({ uiPrefs: { tabOrder: "recent" } }, 3);
    expect(state.uiPrefs.tabOrder).toBe("manual");
  });

  it("v1(구버전)에서 올라오는 경로에서도 내린다", () => {
    const state = migratePersistedState({ uiPrefs: { tabOrder: "recent" } }, 1);
    expect(state.uiPrefs.tabOrder).toBe("manual");
  });

  it("명시적으로 manual을 저장해 둔 값은 건드리지 않는다", () => {
    expect(migratePersistedState({ uiPrefs: { tabOrder: "manual" } }, 3).uiPrefs.tabOrder)
      .toBe("manual");
  });

  it("이미 v4면 그대로 둔다 — 사용자가 고른 recent를 되돌리지 않는다", () => {
    expect(migratePersistedState({ uiPrefs: { tabOrder: "recent" } }, 4).uiPrefs.tabOrder)
      .toBe("recent");
  });

  it("uiPrefs가 없어도 깨지지 않는다", () => {
    expect(migratePersistedState({}, 3).uiPrefs.tabOrder).toBe("manual");
  });

  it("다른 uiPrefs 값은 보존한다", () => {
    const state = migratePersistedState(
      { uiPrefs: { tabOrder: "recent", terminalFontFamily: "Menlo", minimap: false } },
      3,
    );
    expect(state.uiPrefs.terminalFontFamily).toBe("Menlo");
    expect(state.uiPrefs.minimap).toBe(false);
  });
});

describe("normalizePersistedState — 새 영속 필드", () => {
	it("drops duplicated runtime authority from every persisted Agent pane", () => {
		const managedBinding = {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId: "session-current",
			workspaceId: "workspace-current",
			backendProfileId: "local",
			createIdempotencyKey: "create-current",
			stopFence: {
				runnerPrincipal: "runner-principal",
				runnerInstance: "runner-instance",
				channelEpoch: "1",
				hostInstanceId: "host-instance",
				terminalEpoch: "terminal-epoch",
			},
		};
		const panels: Record<
			string,
			{ contentComponent: string; params: Record<string, unknown> }
		> = Object.fromEntries(
			Array.from({ length: 32 }, (_, index) => {
				const agentId = `agent-${index}`;
				return [
					`agent:${agentId}`,
					{
						contentComponent: "agent",
						params: {
							agentId,
							binding:
								index % 2 === 0
									? managedBinding
									: {
										...managedBinding,
										source: "ssh",
										hostId: "build-host",
										commandBridgeNonce: "bridge-nonce",
									},
							sessionId: `legacy-${index}`,
							backendProfileId: "stale-profile",
						},
					},
				] as const;
			}),
		);
		panels["term:ordinary"] = {
			contentComponent: "terminal",
			params: { binding: managedBinding },
		};
		panels["agent:canonical"] = {
			contentComponent: "agent",
			params: { agentId: "stale-owner", binding: managedBinding },
		};

		const state = normalizePersistedState({
			layouts: { main: { panels } },
		});
		const normalized = state.layouts.main as {
			panels: Record<string, { params: Record<string, unknown> }>;
		};

		for (let index = 0; index < 32; index += 1) {
			expect(normalized.panels[`agent:agent-${index}`]?.params).toEqual({
				agentRef: { agentId: `agent-${index}` },
			});
		}
		expect(normalized.panels["term:ordinary"]?.params.binding).toEqual(
			managedBinding,
		);
		expect(normalized.panels["agent:canonical"]?.params).toEqual({
			agentRef: { agentId: "canonical" },
		});
	});

  it("repairs a pane written with addPanel's `component` key into Dockview's serialized shape", () => {
    const written = {
      id: "term:remote",
      component: "terminal",
      title: "remote",
      params: { sessionId: "standalone_x" },
    };
    const repaired = {
      id: "term:remote",
      contentComponent: "terminal",
      title: "remote",
      params: { sessionId: "standalone_x" },
    };

    const hydrated = normalizePersistedState({
      layouts: { main: { panels: { "term:remote": written } } },
    });
    expect(hydrated.layouts.main).toEqual({
      panels: { "term:remote": repaired },
    });

    const persisted = persistedSlice({
      ...hydrated,
      layouts: { main: { panels: { "term:remote": written } } },
    });
    expect(persisted.layouts.main).toEqual({
      panels: { "term:remote": repaired },
    });
  });

  it("normalizes terminal line height at the persistence boundary", () => {
    expect(
      normalizePersistedState({ uiPrefs: { terminalLineHeight: 1.43 } })
        .uiPrefs.terminalLineHeight,
    ).toBe(1.45);
    expect(
      normalizePersistedState({ uiPrefs: { terminalLineHeight: "broken" } })
        .uiPrefs.terminalLineHeight,
    ).toBe(DEFAULT_TERMINAL_LINE_HEIGHT);
  });

  it("discards the retired opacity slider and Dure Tag's team choice while preserving pane spacing", () => {
    const state = normalizePersistedState({
      uiPrefs: { surfaceOpacity: 30, slackTeamProfileId: "team", splitterSize: 7 },
    });
    expect(state.uiPrefs).not.toHaveProperty("surfaceOpacity");
    expect(state.uiPrefs).not.toHaveProperty("slackTeamProfileId");
    expect(state.uiPrefs.splitterSize).toBe(7);
  });

  it("keeps only active terminal preferences at the persistence boundary", () => {
    expect(
      normalizePersistedState({
        terminalPrefs: {
          copyOnSelect: false,
          osc52: "invalid",
          gpu: "on",
          scrollbackLines: 50_000,
        },
      }).terminalPrefs,
    ).toEqual({ copyOnSelect: false, osc52: true });
  });

	it("keeps a usage ring hidden that its former preference hid", () => {
		const prefs = (uiPrefs: Record<string, unknown>) =>
			normalizePersistedState({ uiPrefs }).uiPrefs;
		const former = prefs({ showClaudeUsage: true, showCodexUsage: false });
		expect(former.hiddenUsageProviders).toEqual(["codex"]);
		expect("showClaudeUsage" in former || "showCodexUsage" in former).toBe(false);
		expect(prefs({}).hiddenUsageProviders).toEqual([]);
		// The list outranks a former preference an older window wrote back.
		expect(
			prefs({ hiddenUsageProviders: ["antigravity"], showCodexUsage: false })
				.hiddenUsageProviders,
		).toEqual(["antigravity"]);
	});

	it("ignores legacy and unknown Spaces views without losing other preferences", () => {
		for (const groupBy of ["space", "repository", "status", "updated", "environment", "location", "machine"]) {
			const { uiPrefs } = normalizePersistedState({ uiPrefs: {
				spacesGroupBy: groupBy, spacesViewOptions: { groupBy, orderBy: "status", filters: { status: ["input"] } },
				confirmClosePinnedTab: false,
			} });
			expect(uiPrefs).not.toHaveProperty("spacesGroupBy");
			expect(uiPrefs).not.toHaveProperty("spacesViewOptions");
			expect(uiPrefs.confirmClosePinnedTab).toBe(false);
		}
	});

	it("normalizes Sessions view options at the persistence boundary", () => {
		expect(
			normalizePersistedState({
				uiPrefs: {
					sessionsViewOptions: {
						groupBy: "provider",
						orderBy: "oldest",
						paneFilter: "open_only",
					},
				},
			}).uiPrefs.sessionsViewOptions,
		).toEqual({
			groupBy: "provider",
			orderBy: "oldest",
			paneFilter: "open_only",
		});
		expect(
			normalizePersistedState({
				uiPrefs: {
					sessionsViewOptions: {
						groupBy: "machine",
						orderBy: "oldest",
						paneFilter: "everything",
					},
				},
			}).uiPrefs.sessionsViewOptions,
		).toEqual({
			groupBy: "repository",
			orderBy: "oldest",
			paneFilter: "all",
		});
	});

  it("깨진 저장분을 걸러낸다", () => {
    const state = normalizePersistedState({
      desktopVisits: { a: 1, bad: "x", nan: Number.NaN },
      pinnedPanes: { "desk:a": true, "desk:b": false, "desk:c": "yes" },
      shortcutOverrides: {
        good: { mod: true, shift: false, alt: false, key: "k" },
        cleared: null,
        bad: { mod: "yes" },
        empty: { mod: true, shift: false, alt: false, key: "" },
      },
    });
    expect(state.spaceVisits).toEqual({ a: 1 });
    expect(state.pinnedPanes).toEqual({ "desk:a": true });
    expect(Object.keys(state.shortcutOverrides).sort()).toEqual(["cleared", "good"]);
    // null은 "일부러 비운 할당"이라 유효한 값이다.
    expect(state.shortcutOverrides.cleared).toBeNull();
  });

  it("필드가 통째로 없거나 배열이어도 빈 객체로 시작한다", () => {
    const state = normalizePersistedState({ desktopVisits: [], pinnedPanes: null });
    expect(state.spaceVisits).toEqual({});
    expect(state.pinnedPanes).toEqual({});
    expect(state.shortcutOverrides).toEqual({});
  });

  it.each([[undefined, []], ["build", []], [{ build: true }, []], [["build", 42, "", null, "build"], ["build"]]])(
    "reads only server IDs from the stored list of command messages (%j)", (value, off) => {
      const notifyPrefs = { terminalBell: false, ...(value === undefined ? {} : { commandMessagesOff: value }) };
      expect(normalizePersistedState({ notifyPrefs }).notifyPrefs)
        .toMatchObject({ commandMessagesOff: off, terminalBell: false });
    },
  );

  it("round-trips the servers with command messages off", () => {
    const notifyPrefs = { commandMessagesOff: ["build", "gpu"] };
    const saved = persistedSlice(normalizePersistedState({ notifyPrefs }));
    expect(normalizePersistedState(saved).notifyPrefs.commandMessagesOff).toEqual(["build", "gpu"]);
  });

  it("구버전 빈 알림음은 시스템 기본음으로 정규화하고 명시적 무음은 보존한다", () => {
    expect(normalizePersistedState({ notifyPrefs: { sound: "" } }).notifyPrefs.sound)
      .toBe("__system__");
    expect(normalizePersistedState({ notifyPrefs: { sound: "__none__" } }).notifyPrefs.sound)
      .toBe("__none__");
    expect(normalizePersistedState({ notifyPrefs: { sound: 42 } }).notifyPrefs.sound)
      .toBe("__system__");
  });

  it("loads and saves a state an older build saved without its finished-turn switches, and keeps the rest (#3124)", () => {
    const saved = {
      notifyPrefs: { agentDone: false, managedAgentDone: true, approvalRequired: false, sound: "Ping" },
    };
    const loaded = normalizePersistedState(saved);
    expect(loaded.notifyPrefs).not.toHaveProperty("agentDone");
    expect(loaded.notifyPrefs).not.toHaveProperty("managedAgentDone");
    expect(loaded.notifyPrefs).toMatchObject({ enabled: true, approvalRequired: false, sound: "Ping" });

    const written = JSON.parse(JSON.stringify(persistedSlice(loaded)));
    expect(written.notifyPrefs).not.toHaveProperty("agentDone");
    expect(written.notifyPrefs).not.toHaveProperty("managedAgentDone");
    expect(written.notifyPrefs).toMatchObject({ approvalRequired: false, sound: "Ping" });
    // An older version's state takes the same road through its migration.
    expect(migratePersistedState(saved, 0).notifyPrefs).not.toHaveProperty("agentDone");
  });

  it("pre-rename built-in theme ids를 읽은 즉시 canonical state로 바꾼다", () => {
    const state = normalizePersistedState({
      uiPrefs: {
        themeScheme: { dark: "hebbian-dark", light: "hebbian-light" },
      },
    });

    expect(state.uiPrefs.themeScheme).toEqual({
      dark: "dure-dark",
      light: "dure-light",
    });
    expect(JSON.stringify(persistedSlice(state))).not.toContain("hebbian-");
  });
});

describe("migratePersistedState — v5 배선된 기본값", () => {
  // (비활성 창 불투명도 마이그레이션은 흐리기 기능 제거와 함께 걷혔다 —
  // 저장에 남은 키는 읽는 곳이 없다.)

  it("자동 저장은 꺼진다 — 사용자 몰래 디스크에 쓰지 않는다", () => {
    expect(migratePersistedState({ uiPrefs: { autoSaveFiles: true } }, 4).uiPrefs.autoSaveFiles)
      .toBe(false);
  });

  it("diff 줄바꿈은 켜진다 — 배선 전 동작이 무조건 줄바꿈이었다", () => {
    expect(migratePersistedState({ uiPrefs: { diffWordWrap: false } }, 4).uiPrefs.diffWordWrap)
      .toBe(true);
  });

  it("일부러 바꿔 둔 값은 건드리지 않는다", () => {
    const state = migratePersistedState(
      { uiPrefs: { autoSaveFiles: false, diffWordWrap: true } },
      4,
    );
    expect(state.uiPrefs.autoSaveFiles).toBe(false);
    expect(state.uiPrefs.diffWordWrap).toBe(true);
  });

  it("이미 v5면 그대로 둔다", () => {
    expect(migratePersistedState({ uiPrefs: { autoSaveFiles: true } }, 5).uiPrefs.autoSaveFiles)
      .toBe(true);
  });

  it("v3에서 올라와도 v4·v5 마이그레이션이 함께 걸린다", () => {
    const state = migratePersistedState(
      { uiPrefs: { tabOrder: "recent", autoSaveFiles: true } },
      3,
    );
    expect(state.uiPrefs.tabOrder).toBe("manual");
    expect(state.uiPrefs.autoSaveFiles).toBe(false);
  });
});

describe("migratePersistedState — v9 pane 간격", () => {
  it("migrates the retired 6px default to the current default", () => {
    expect(
      migratePersistedState({ uiPrefs: { splitterSize: 6 } }, 8).uiPrefs
        .splitterSize,
    ).toBe(DEFAULT_UI_PREFS.splitterSize);
  });

  it("v1(구버전)에서 올라오는 경로에서도 내린다", () => {
    expect(
      migratePersistedState({ uiPrefs: { splitterSize: 6 } }, 1).uiPrefs
        .splitterSize,
    ).toBe(DEFAULT_UI_PREFS.splitterSize);
  });

  it("6이 아닌 명시값(4)은 건드리지 않는다", () => {
    expect(
      migratePersistedState({ uiPrefs: { splitterSize: 4 } }, 8).uiPrefs
        .splitterSize,
    ).toBe(4);
  });

  it("이미 v9면 저장된 6을 그대로 둔다", () => {
    expect(
      migratePersistedState({ uiPrefs: { splitterSize: 6 } }, 9).uiPrefs
        .splitterSize,
    ).toBe(6);
  });
});

describe("migratePersistedState — pane divider default", () => {
  it("moves the previous default once and preserves subsequent choices", () => {
    expect(migratePersistedState({ uiPrefs: { splitterSize: 2 } }, 9).uiPrefs.splitterSize)
      .toBe(DEFAULT_UI_PREFS.splitterSize);
    expect(migratePersistedState({ uiPrefs: { splitterSize: 7 } }, 9).uiPrefs.splitterSize)
      .toBe(7);
    expect(migratePersistedState({ uiPrefs: { splitterSize: 2 } }, 10).uiPrefs.splitterSize)
      .toBe(2);
  });
});

describe("Auto on upgrade", () => {
  it("does not migrate a new install or an explicit choice", () => {
    expect(normalizePersistedState({}).defaultProviderUpgrade).toBeUndefined();
    expect(migratePersistedState({ uiPrefs: {} }, 12).defaultProviderUpgrade).toBeUndefined();
    const explicit = migratePersistedState({ uiPrefs: { defaultProvider: "codex" } }, 11);
    expect(explicit.uiPrefs.defaultProvider).toBe("codex");
    expect(explicit.defaultProviderUpgrade).toBeUndefined();
  });

  it("persists pending and moved states until resolved or dismissed", () => {
    const before = migratePersistedState({ uiPrefs: {} }, 11);
    expect(normalizePersistedState(persistedSlice(before)).defaultProviderUpgrade).toBe("pending");
    before.defaultProviderUpgrade = "moved";
    before.uiPrefs.defaultProvider = "claude";
    expect(normalizePersistedState(persistedSlice(before)).defaultProviderUpgrade).toBe("moved");
    before.defaultProviderUpgrade = undefined;
    expect(normalizePersistedState(persistedSlice(before)).defaultProviderUpgrade).toBeUndefined();
  });
});

describe("localNetworkNoticeStarterBuild normalization", () => {
  it("preserves valid starter build UUIDs (normalized uppercase) and drops invalid values", () => {
    const uuid = "11111111-2222-3333-4444-5555555555AA";
    expect(
      normalizePersistedState({
        uiPrefs: {
          localNetworkNoticeAnswered: true,
          localNetworkNoticeStarterBuild: uuid.toLowerCase(),
        },
      }).uiPrefs.localNetworkNoticeStarterBuild,
    ).toBe(uuid);
    for (const invalid of ["", "not-a-uuid", 123, null, {}]) {
      expect(
        normalizePersistedState({
          uiPrefs: { localNetworkNoticeStarterBuild: invalid },
        }).uiPrefs.localNetworkNoticeStarterBuild,
      ).toBeUndefined();
    }
  });
});
