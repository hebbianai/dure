// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, SshConfigScan, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
  backendSupports: vi.fn(async (feature: string) =>
    feature === "ssh.host-accepted-keys-v1" || feature === "ssh.host-key-asks-v1"),
  sshDureAcceptedKeys: vi.fn(async (): Promise<import("@/lib/ipc").SshAcceptedKey[]> => []),
  sshHostKeyAsks: vi.fn(async (): Promise<import("@/lib/ipc").SshKeyAsk[]> => []),
  sshHostKeyAskAgain: vi.fn(async () => true),
  sshHostKeysForget: vi.fn(async () => 0),
  sshHostKeyWithdraw: vi.fn(async () => 1),
  sshCredentialClaimActivate: vi.fn(),
  sshCredentialClaimRetire: vi.fn(),
  sshCredentialClaimStage: vi.fn(),
  sshConfigHosts: vi.fn(),
  sshSecretCopy: vi.fn(),
  sshSecretSet: vi.fn(),
  openTerminalPanel: vi.fn(),
  routeCheck: vi.fn(),
  routeRead: vi.fn(),
  remotePortsSupported: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  confirm: vi.fn(),
  message: vi.fn(),
  open: vi.fn(),
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/ipc")>()),
  sshCredentialClaimActivate: mocks.sshCredentialClaimActivate,
  sshCredentialClaimRetire: mocks.sshCredentialClaimRetire,
  sshCredentialClaimStage: mocks.sshCredentialClaimStage,
  sshConfigHosts: mocks.sshConfigHosts,
  backendSupports: mocks.backendSupports,
  sshDureAcceptedKeys: mocks.sshDureAcceptedKeys,
  sshHostKeyAsks: mocks.sshHostKeyAsks,
  sshHostKeyAskAgain: mocks.sshHostKeyAskAgain,
  sshHostKeysForget: mocks.sshHostKeysForget,
  sshHostKeyWithdraw: mocks.sshHostKeyWithdraw,
  sshSecretCopy: mocks.sshSecretCopy,
  sshSecretSet: mocks.sshSecretSet,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({ openTerminalPanel: mocks.openTerminalPanel }));
vi.mock("@/lib/ipc/remotePorts", async (original) => ({
  ...(await original<typeof import("@/lib/ipc/remotePorts")>()),
  remotePortsSupported: mocks.remotePortsSupported,
  remotePortForwards: async () => [],
}));
const backendHosts = vi.hoisted(() => new Set<string>());
const messagesStopFor = vi.hoisted(() => ({ hosts: undefined as string[] | undefined }));
const catalog = vi.hoisted(() => ({ profiles: [] as unknown[], read: vi.fn() }));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
  ...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
  listDureBackendProfilesIfAny: catalog.read,
}));
/** The removal's own steps, as they are unless a test answers for them. */
const removal = vi.hoisted(() => ({ execute: vi.fn(), plan: vi.fn(), forget: vi.fn() }));
vi.mock("@/lib/agents/resourceLifecycle", async (original) => {
  const actual = await original<typeof import("@/lib/agents/resourceLifecycle")>();
  return {
    ...actual,
    executeSshHostRemoval: (...args: Parameters<typeof actual.executeSshHostRemoval>) =>
      (removal.execute(...args) as Promise<never> | undefined) ??
      actual.executeSshHostRemoval(...args),
  };
});
vi.mock("@/lib/agents/sshHostRemovalPlan", async (original) => ({
  ...(await original<typeof import("@/lib/agents/sshHostRemovalPlan")>()),
  readSshHostRemovalPlan: async (hostId: string) =>
    (await removal.plan()) ??
    (await original<typeof import("@/lib/agents/sshHostRemovalPlan")>()).readSshHostRemovalPlan(hostId),
  forgetSshHostBackendProfile: async (plan: SshHostRemovalPlan) => {
    const actual = await original<typeof import("@/lib/agents/sshHostRemovalPlan")>();
    return removal.forget.getMockImplementation()
      ? removal.forget(plan)
      : actual.forgetSshHostBackendProfile(plan);
  },
  sshHostHasBackendProfile: async (hostId: string) => backendHosts.has(hostId),
  messagesStoppedWithHost: async () => messagesStopFor.hosts,
}));
vi.mock("@/lib/ssh/sshConfigAliasRoute", async (original) => ({
  ...(await original<typeof import("@/lib/ssh/sshConfigAliasRoute")>()),
  resolveSshConfigAlias: mocks.routeCheck,
  readSshConfigAliasRoute: mocks.routeRead,
}));

import { AddSshHostDialog } from "@/components/ssh/SshHostDialogs";
import { SshPane } from "@/components/ssh/SshPane";
import {
  planSshHostRemoval,
  type SshHostRemovalPlan,
} from "@/lib/agents/sshHostRemovalPlan";
import { SshHostUnreachedError } from "@/lib/agents/sshHostUnreached";
import { setLang, t } from "@/lib/i18n";
import { useBackendHostRequestStore } from "@/lib/platform/backendActions";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { updateSshHostCredentialsDurably } from "@/lib/ssh/sshCredentialLifecycle";
import {
  SSH_CONFIG_HOST_DRAG_TYPE,
  sameSshHostPlace,
  sshConfigHostDraft,
  sshConfigHostId,
} from "@/lib/ssh/sshConfigRegistration";
import {
  normalizePersistedState,
  persistedSlice,
} from "@/lib/persistence/persistedAppState";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import {
  DURABLE_APP_STORE_NAME,
  durableAppStorage,
  PERSIST_VERSION,
  useStore,
} from "@/store";

const scan: SshConfigScan = {
  files: [
    {
      path: "/home/me/.ssh/config",
      displayPath: "~/.ssh/config",
      hosts: [
        { alias: "gate1", hostName: "10.0.0.1", user: "ubuntu", port: 22 },
        { alias: "clink", hostName: "clink.example.com" },
      ],
    },
  ],
  defaultUser: "me",
};

/** 등록되고 나면 같은 호스트가 등록 목록에도 생긴다 — 드래그 가능한 설정 파일 행만
 *  고른다. 행은 user@host:port를 data-ssh-host로 든다(OS 툴팁 title은 2026-09-09에
 *  걷어냈다). */
function configRow(target: string): HTMLElement {
  const row = Array.from(
    document.querySelectorAll<HTMLElement>(`[data-ssh-host="${target}"]`),
  ).find((el) => el.getAttribute("draggable") === "true");
  if (!row) throw new Error(`설정 파일 행을 찾지 못했습니다: ${target}`);
  return row;
}

/** Where the backend says an alias leads. Of a saved Host, it accepts the
 *  address it was saved with, and another only for the `sameMachine`. */
function leadsTo(
  over: Partial<
    Pick<SshHostConfig, "host" | "port" | "user" | "knownHostsName" | "routeDigest">
  > = {},
  sameMachine = false,
) {
  const address = { host: "10.0.0.1", port: 22, user: "ubuntu", ...over };
  return async (_alias: string, saved?: SshHostConfig) => ({
    address,
    accepted:
      saved === undefined ||
      (sameMachine && saved.auth !== "password") ||
      sameSshHostPlace(saved, address),
  });
}

/** The line under a config row's alias that says where it goes. */
function routeLine(row: HTMLElement): string | undefined {
  return row.querySelector('[data-slot="clamped-text"]')?.textContent ?? undefined;
}

/** What the dialog and the rows read, as a test has `routeCheck` answer for
 *  registration: a destination it follows, or one OpenSSH can't resolve. The
 *  calls go through `routeCheck` in the order the dialog makes them. */
async function readThroughCheck(alias: string, saved?: SshHostConfig) {
  try {
    const destination = await mocks.routeCheck(alias, saved);
    return destination && { kind: "follows", destination: { proxy: null, ...destination } };
  } catch (detail) {
    return { kind: "unresolved", detail };
  }
}

/** jsdom에는 DataTransfer가 없다 — 드래그가 실제로 쓰는 부분만 흉내낸다. */
function makeDataTransfer() {
  const store = new Map<string, string>();
  return {
    effectAllowed: "none",
    dropEffect: "none",
    setData: (type: string, value: string) => void store.set(type, value),
    getData: (type: string) => store.get(type) ?? "",
    get types() {
      return [...store.keys()];
    },
  };
}

async function writeDurableSshProjection(update: {
  sshHosts: SshHostConfig[];
  projects?: Project[];
}): Promise<void> {
  await durableAppStorage.transact(DURABLE_APP_STORE_NAME, (current) => {
    const state = normalizePersistedState(current?.state ?? {});
    return {
      value: {
        version: PERSIST_VERSION,
        state: persistedSlice({
          ...state,
          sshHosts: update.sshHosts,
          projects: update.projects ?? state.projects,
        }),
      },
      result: undefined,
    };
  });
}

describe("SshPane — ~/.ssh/config 호스트", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    catalog.read.mockImplementation(async () => catalog.profiles);
    mocks.sshConfigHosts.mockResolvedValue(scan);
    mocks.sshCredentialClaimActivate.mockResolvedValue(undefined);
    mocks.sshCredentialClaimRetire.mockResolvedValue(undefined);
    mocks.sshCredentialClaimStage.mockResolvedValue(undefined);
    mocks.sshSecretSet.mockResolvedValue(undefined);
    mocks.routeCheck.mockResolvedValue(undefined);
    mocks.routeRead.mockImplementation(readThroughCheck);
    mocks.remotePortsSupported.mockResolvedValue(false);
    await durableAppStorage.flush();
    localStorage.clear();
    useStore.setState({
      sshHosts: [],
      projects: [],
      agents: [],
      activeDesktopId: "desktop-main",
    });
    await durableAppStorage.flush();
  });

  afterEach(cleanup);

  it("Connect registers a detected host and opens its terminal exactly once", async () => {
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    fireEvent.click(
      within(configRow("ubuntu@10.0.0.1:22")).getByRole("button", {
        name: "연결",
      }),
    );

    await waitFor(() => expect(mocks.openTerminalPanel).toHaveBeenCalledTimes(1));
    const [host] = useStore.getState().sshHosts;
    expect(host).toMatchObject({ name: "gate1", host: "10.0.0.1", user: "ubuntu" });
    expect(mocks.openTerminalPanel).toHaveBeenCalledWith(
      "desktop-main",
      { kind: "ssh", hostId: host.id, hostName: "gate1", cwd: undefined },
    );

    fireEvent.click(
      within(configRow("ubuntu@10.0.0.1:22")).getByRole("button", {
        name: "연결",
      }),
    );
    await waitFor(() => expect(mocks.openTerminalPanel).toHaveBeenCalledTimes(2));
    expect(useStore.getState().sshHosts).toEqual([host]);
    expect(mocks.openTerminalPanel).toHaveBeenLastCalledWith(
      "desktop-main",
      { kind: "ssh", hostId: host.id, hostName: "gate1", cwd: undefined },
    );
  });

  it("Connect opens a registered host exactly once without registering it again", async () => {
    const host: SshHostConfig = {
      id: "saved-host",
      name: "Saved server",
      host: "saved.example.com",
      port: 22,
      user: "me",
      auth: "auto",
    };
    useStore.setState({ sshHosts: [host] });
    render(<SshPane />);

    fireEvent.click(
      within(
        document.querySelector<HTMLElement>('[data-ssh-host="me@saved.example.com:22"]')!,
      ).getByRole("button", {
        name: "연결",
      }),
    );

    expect(mocks.openTerminalPanel).toHaveBeenCalledTimes(1);
    expect(mocks.openTerminalPanel).toHaveBeenCalledWith(
      "desktop-main",
      { kind: "ssh", hostId: host.id, hostName: host.name, cwd: undefined },
    );
    expect(useStore.getState().sshHosts).toEqual([host]);
    expect(mocks.sshCredentialClaimStage).not.toHaveBeenCalled();
  });

  it("marks a Host whose key was accepted in Dure, and stops trusting it only after a confirm", async () => {
    const accepted: SshHostConfig = {
      id: "db-host",
      name: "Database",
      host: "db.example.com",
      port: 2222,
      user: "me",
      auth: "auto",
    };
    const other: SshHostConfig = { ...accepted, id: "web-host", name: "Web", host: "web.example.com" };
    useStore.setState({ sshHosts: [accepted, other] });
    mocks.sshDureAcceptedKeys.mockResolvedValue([
      {
        name: "[db.example.com]:2222",
        keyType: "ssh-ed25519",
        fingerprint: "SHA256:5ZcI7dQfNeD8KkWnI0Rr8yFQ4b6U1Tq2sL3mVx9oPaE",
        via: "fingerprint",
        at: "2026-12-14T10:00:00Z",
        hostId: accepted.id,
        pinnedByProfiles: ["db-backend"],
      },
    ]);
    render(<SshPane />);

    const row = (address: string) =>
      document.querySelector<HTMLElement>(`[data-ssh-host="${address}"]`)!;
    const mark = await within(row("me@db.example.com:2222")).findByRole("button", {
      name: "Dure에서 수락한 키",
    });
    expect(
      within(row("me@web.example.com:2222")).queryByRole("button", { name: "Dure에서 수락한 키" }),
    ).toBeNull();

    fireEvent.click(mark);
    const facts = await screen.findByRole("dialog", { name: "Dure에서 수락한 키" });
    fireEvent.click(within(facts).getByText("SHA256:5ZcI7dQfNeD8KkWnI0Rr8yFQ4b6U1Tq2sL3mVx9oPaE", { exact: false }));
    expect(facts.textContent).toContain("SHA256:5ZcI7dQfNeD8KkWnI0Rr8yFQ4b6U1Tq2sL3mVx9oPaE");
    expect(facts.textContent).toContain("ssh-ed25519");
    expect(facts.textContent).toContain("CLI에서 수락");
    expect(facts.textContent).toContain("db-backend");
    // Taking the key back takes it from the profile too.
    expect(facts.textContent).toContain("프로필을 다시 추가할 때까지 연결할 수 없습니다");
    // The mark opens the key, not a terminal.
    expect(mocks.openTerminalPanel).not.toHaveBeenCalled();

    fireEvent.click(within(facts).getByRole("button", { name: "신뢰 중단" }));
    expect(mocks.sshHostKeyWithdraw).not.toHaveBeenCalled();
    // The sentence is the question: no second label beside the answers.
    const confirm = within(facts).getByRole("alertdialog", {
      name: "이 키를 더 이상 신뢰하지 않을까요?",
    });
    expect(confirm.textContent).toContain("열린 연결은 닫힐 때까지 유지됩니다");
    expect(facts.textContent).not.toContain("이 키를 더 이상 신뢰하지 않을까요?");
    const stop = within(confirm).getByRole("button", { name: "신뢰 중단" });
    expect(document.activeElement).toBe(stop);
    fireEvent.click(stop);
    await waitFor(() =>
      expect(mocks.sshHostKeyWithdraw).toHaveBeenCalledWith(
        accepted.id,
        "SHA256:5ZcI7dQfNeD8KkWnI0Rr8yFQ4b6U1Tq2sL3mVx9oPaE",
      ),
    );
    // Nothing pressed inside the popover reached the row behind it.
    expect(mocks.openTerminalPanel).not.toHaveBeenCalled();
  });

  it("marks a Host whose key waits for the person, and asks again about a declined one from its row", async () => {
    const waiting: SshHostConfig = {
      id: "db-host",
      name: "Database",
      host: "db.example.com",
      port: 2222,
      user: "me",
      auth: "auto",
    };
    const declined: SshHostConfig = { ...waiting, id: "web-host", name: "Web", host: "web.example.com" };
    useStore.setState({ sshHosts: [waiting, declined] });
    const ask = (host: SshHostConfig, state: "waiting" | "declined") => ({
      name: `[${host.host}]:2222`,
      hostId: host.id,
      keyType: "ssh-ed25519",
      fingerprint: `SHA256:${host.id}-key`,
      state,
      since: "2026-12-14T10:00:00Z",
      earlier: [],
      replaces: [],
      changedBefore: [],
    });
    mocks.sshHostKeyAsks.mockResolvedValue([ask(waiting, "waiting"), ask(declined, "declined")]);
    render(<SshPane />);

    const row = (address: string) =>
      document.querySelector<HTMLElement>(`[data-ssh-host="${address}"]`)!;
    // A waiting key is answered on the corner's card; its mark brings the card forward.
    await within(row("me@db.example.com:2222")).findByRole("button", { name: "응답을 기다리는 키" });
    expect(within(row("me@db.example.com:2222")).queryByRole("button", { name: "거절한 키" })).toBeNull();

    fireEvent.click(within(row("me@web.example.com:2222")).getByRole("button", { name: "거절한 키" }));
    const facts = await screen.findByRole("dialog", { name: "거절한 키" });
    expect(facts.textContent).toContain("ssh-ed25519 SHA256:web-host-key");
    fireEvent.click(within(facts).getByRole("button", { name: "다시 묻기" }));
    // About the key the row shows, under its name, and no other.
    await waitFor(() =>
      expect(mocks.sshHostKeyAskAgain).toHaveBeenCalledWith(
        "web-host",
        "[web.example.com]:2222",
        "SHA256:web-host-key",
      ),
    );
    expect(mocks.openTerminalPanel).not.toHaveBeenCalled();
    mocks.sshHostKeyAsks.mockResolvedValue([]);
  });

  it("asks to remove a Host and stop trusting its key in one question, without a cleanup line of zeros", async () => {
    const accepted: SshHostConfig = {
      id: "db-host",
      name: "Database",
      host: "db.example.com",
      port: 2222,
      user: "me",
      auth: "auto",
    };
    const plain: SshHostConfig = { ...accepted, id: "web-host", name: "Web", host: "web.example.com" };
    useStore.setState({ sshHosts: [accepted, plain] });
    mocks.sshDureAcceptedKeys.mockResolvedValue([
      {
        name: "[db.example.com]:2222",
        keyType: "ssh-ed25519",
        fingerprint: "SHA256:5ZcI7dQfNeD8KkWnI0Rr8yFQ4b6U1Tq2sL3mVx9oPaE",
        via: "fingerprint",
        at: "2026-12-14T10:00:00Z",
        hostId: accepted.id,
        pinnedByProfiles: [],
      },
    ]);
    render(<SshPane />);
    const row = (address: string) =>
      document.querySelector<HTMLElement>(`[data-ssh-host="${address}"]`)!;
    await within(row("me@db.example.com:2222")).findByRole("button", { name: "Dure에서 수락한 키" });

    const removal = async (address: string) => {
      fireEvent.contextMenu(row(address));
      fireEvent.click(await screen.findByRole("menuitem", { name: "호스트 제거" }));
      return (await screen.findByRole("alertdialog")).getAttribute("aria-label");
    };
    expect(await removal("me@db.example.com:2222")).toBe(
      "'Database'를 제거하고 키 신뢰도 중단할까요? 원격 폴더와 워크트리는 삭제하지 않습니다.",
    );
    fireEvent.click(screen.getByRole("button", { name: "취소" }));
    expect(await removal("me@web.example.com:2222")).toBe(
      "'Web' 호스트를 제거할까요? 원격 폴더와 워크트리는 삭제하지 않습니다.",
    );
  });

  it("counts a Chat agent of no project here in the removal of the Host its backend is on", async () => {
    const host: SshHostConfig = {
      id: "ssh-build",
      name: "Build",
      host: "build.example.com",
      port: 22,
      user: "me",
      auth: "auto",
    };
    const chat = (id: string, backendProfileId: string) =>
      agentFixture({
        id,
        projectId: id,
        sessionId: id,
        sessionKind: "ssh",
        interactionProfile: {
          schemaVersion: 1,
          kind: "structured_protocol",
          backendProfileId,
          interactionSessionId: `interaction-${id}`,
        },
      });
    useStore.setState({
      sshHosts: [host],
      agents: [chat("there", "build-backend"), chat("unknown", "ssh-build")],
    });
    catalog.profiles = [
      testDureBackendProfile("build-backend", "ssh", {
        target: {
          source: "ssh",
          hostId: "build-backend",
          appHostId: host.id,
          remote: { host: host.host, port: host.port, user: host.user },
        },
      }),
    ];
    try {
      render(<SshPane />);
      fireEvent.contextMenu(
        document.querySelector<HTMLElement>('[data-ssh-host="me@build.example.com:22"]')!,
      );
      fireEvent.click(await screen.findByRole("menuitem", { name: "호스트 제거" }));
      expect((await screen.findByRole("alertdialog")).getAttribute("aria-label")).toContain(
        t("ssh.removeHost.cleanupSummary", { projects: 0, agents: 1, sessions: 1 }),
      );
    } finally {
      catalog.profiles = [];
    }
  });

  describe("while the backend profiles can't be read", () => {
    const host: SshHostConfig = {
      id: "ssh-build",
      name: "Build",
      host: "build.example.com",
      port: 22,
      user: "me",
      auth: "auto",
    };
    const chatOn = (backendProfileId: string) =>
      agentFixture({
        id: "chat",
        projectId: "chat",
        sessionId: "chat",
        sessionKind: "ssh",
        interactionProfile: {
          schemaVersion: 1,
          kind: "structured_protocol",
          backendProfileId,
          interactionSessionId: "interaction-chat",
        },
      });
    const askToRemove = async () => {
      // As the app's native side rejects: no Error.
      catalog.read.mockRejectedValue({
        code: "backend_transport_profile_invalid",
        message: "the profiles can't be read",
      });
      render(<SshPane />);
      fireEvent.contextMenu(
        document.querySelector<HTMLElement>('[data-ssh-host="me@build.example.com:22"]')!,
      );
      fireEvent.click(await screen.findByRole("menuitem", { name: "호스트 제거" }));
    };

    it("keeps the Host and says so when a Chat agent's server is not known", async () => {
      const { message } = await import("@tauri-apps/plugin-dialog");
      useStore.setState({ sshHosts: [host], agents: [chatOn("build-backend")] });
      await askToRemove();

      await waitFor(() =>
        expect(message).toHaveBeenCalledExactlyOnceWith(
          t("ssh.removeHost.cleanupFailed", { error: "Error: the profiles can't be read" }),
          { title: t("ssh.removeHost.failedTitle"), kind: "error" },
        ),
      );
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(useStore.getState().sshHosts).toEqual([host]);
    });

    it("asks at once, without reading them, when every agent's place is known", async () => {
      const { message } = await import("@tauri-apps/plugin-dialog");
      useStore.setState({ sshHosts: [host], agents: [chatOn("local")] });
      await askToRemove();

      expect(await screen.findByRole("alertdialog")).toBeTruthy();
      expect(catalog.read).not.toHaveBeenCalled();
      expect(message).not.toHaveBeenCalled();
    });

    it("keeps the Host and says so once the removal is confirmed, also without any agent", async () => {
      const { message } = await import("@tauri-apps/plugin-dialog");
      useStore.setState({ sshHosts: [host], agents: [] });
      await askToRemove();
      await screen.findByRole("alertdialog");
      fireEvent.click(screen.getByRole("button", { name: t("ssh.removeHost.confirmLabel") }));

      await waitFor(() =>
        expect(message).toHaveBeenCalledExactlyOnceWith(
          t("ssh.removeHost.cleanupFailed", { error: "Error: the profiles can't be read" }),
          { title: t("ssh.removeHost.failedTitle"), kind: "error" },
        ),
      );
      expect(useStore.getState().sshHosts).toEqual([host]);
    });
  });

  describe("when the server could not be reached to stop its agents (#4297)", () => {
    const name = "build-box-".repeat(12);
    const host: SshHostConfig = {
      id: "ssh-build",
      name,
      host: "build.example.com",
      port: 22,
      user: "me",
      auth: "auto",
    };
    const chat = (id: string) =>
      agentFixture({ id, projectId: id, sessionId: id, sessionKind: "ssh" });
    const unreached = new SshHostUnreachedError("hmux_ssh_unreachable: gone");
    const fail = async (error: unknown, agents = 1) => {
      removal.execute.mockRejectedValueOnce(error);
      useStore.setState({ sshHosts: [host] });
      render(<SshPane />);
      fireEvent.contextMenu(
        document.querySelector<HTMLElement>('[data-ssh-host="me@build.example.com:22"]')!,
      );
      const plan = {
        ...planSshHostRemoval(host.id),
        agents: Array.from({ length: agents }, (_, index) => chat(`agent-${index}`)),
      };
      removal.plan.mockResolvedValueOnce(plan);
      fireEvent.click(
        await screen.findByRole("menuitem", { name: t("ssh.removeHost.action") }),
      );
      fireEvent.click(await screen.findByRole("button", { name: t("ssh.removeHost.confirmLabel") }));
      return plan;
    };
    const appOnly = () => screen.getByRole("button", { name: t("ssh.removeHost.fromAppOnly") });
    const keep = () => screen.getByRole("button", { name: t("ssh.removeHost.keep") });

    beforeEach(() => {
      removal.forget.mockResolvedValue(undefined);
    });

    afterEach(() => {
      removal.execute.mockReset();
      removal.plan.mockReset();
      removal.forget.mockReset();
      setLang("ko");
    });

    it.each([
      ["en", 1, `Dure could not reach '${name}' to stop its agent. If you remove it from this app only, the agent may still be running there.`],
      ["en", 2, `Dure could not reach '${name}' to stop its 2 agents. If you remove it from this app only, they may still be running there.`],
      ["ko", 1, `Dure가 '${name}'에 연결하지 못해 그곳의 에이전트를 중지하지 못했습니다. 이 앱에서만 제거하면 에이전트가 그곳에서 계속 실행 중일 수 있습니다.`],
      ["ko", 2, `Dure가 '${name}'에 연결하지 못해 그곳의 에이전트 2개를 중지하지 못했습니다. 이 앱에서만 제거하면 에이전트들이 그곳에서 계속 실행 중일 수 있습니다.`],
    ] as const)("says so in %s for %i, with the whole name, and keeps it by default", async (language, agents, text) => {
      const { message } = await import("@tauri-apps/plugin-dialog");
      setLang(language);
      await fail(unreached, agents);

      const dialog = await screen.findByRole("dialog");
      const said = within(dialog).getByText(text);
      expect(said.className).not.toMatch(/line-clamp|truncate/);
      expect(document.activeElement).toBe(keep());
      expect(appOnly().textContent).toBe(
        language === "en" ? "Remove from this app only" : "이 앱에서만 제거",
      );
      expect(message).not.toHaveBeenCalled();
    });

    it("removes it from this app only, once, however often it is pressed", async () => {
      const plan = await fail(unreached);
      await screen.findByRole("dialog");
      let done = () => {};
      removal.execute.mockImplementationOnce(
        () => new Promise((resolve) => (done = () => resolve(plan))),
      );
      const button = appOnly();
      act(() => {
        button.click();
        button.click();
      });
      fireEvent.click(button);
      fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });

      expect(removal.execute).toHaveBeenCalledTimes(2);
      expect(removal.execute).toHaveBeenLastCalledWith(plan, { fromAppOnly: true });
      expect(screen.getByRole("dialog")).toBeTruthy();
      expect(removal.forget).not.toHaveBeenCalled();
      await act(async () => done());

      // This computer's backend profile for it goes the way it always does.
      await waitFor(() => expect(removal.forget).toHaveBeenCalledExactlyOnceWith(plan));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    });

    it.each([
      ["Keep", () => fireEvent.click(keep())],
      ["Escape", () => fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" })],
    ])("changes nothing on %s", async (_way, close) => {
      await fail(unreached);
      await screen.findByRole("dialog");
      close();

      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(removal.execute).toHaveBeenCalledOnce();
      expect(removal.forget).not.toHaveBeenCalled();
      expect(useStore.getState().sshHosts).toEqual([host]);
    });

    it("says that it was kept, as ever, when its agents changed since the question", async () => {
      const { message } = await import("@tauri-apps/plugin-dialog");
      await fail(unreached);
      await screen.findByRole("dialog");
      const changed = new PaneCommandError("pane_changed", "SSH host scope changed");
      removal.execute.mockRejectedValueOnce(changed);
      fireEvent.click(appOnly());

      await waitFor(() =>
        expect(message).toHaveBeenCalledExactlyOnceWith(
          t("ssh.removeHost.cleanupFailed", { error: String(changed) }),
          { title: t("ssh.removeHost.failedTitle"), kind: "error" },
        ),
      );
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(removal.forget).not.toHaveBeenCalled();
    });

    it.each([
      new PaneCommandError("pane_changed", "SSH host scope changed"),
      new Error("the stop was refused"),
      "hmux_ssh_unreachable: could not be reached",
    ])("offers nothing more after another failure (%s)", async (error) => {
      const { message } = await import("@tauri-apps/plugin-dialog");
      await fail(error);

      await waitFor(() =>
        expect(message).toHaveBeenCalledExactlyOnceWith(
          t("ssh.removeHost.cleanupFailed", { error: String(error) }),
          { title: t("ssh.removeHost.failedTitle"), kind: "error" },
        ),
      );
      expect(screen.queryByRole("dialog")).toBeNull();
    });
  });

  it.each([
    [undefined, (): string => ""],
    [[], (): string => `${t("ssh.removeHost.messagesStop")} `],
    [["Build 2", "Build 3"], (): string => `${t("ssh.removeHost.messagesStopAlso", { hosts: "Build 2, Build 3" })} `],
  ])("says a Host's backend keeps running and which messages stop (%s), in a question the row grows to fit, whatever the Host's name", async (hosts, stops) => {
    messagesStopFor.hosts = hosts;
    const long = "build-box-".repeat(12);
    const host: SshHostConfig = {
      id: "build-host",
      name: long,
      host: "build.example.com",
      port: 22,
      user: "me",
      auth: "auto",
    };
    useStore.setState({ sshHosts: [host] });
    backendHosts.add(host.id);
    try {
      render(<SshPane />);
      const row = await waitFor(() =>
        document.querySelector<HTMLElement>('[data-ssh-host="me@build.example.com:22"]')!,
      );
      fireEvent.contextMenu(row);
      fireEvent.click(await screen.findByRole("menuitem", { name: "호스트 제거" }));
      const question = `${t("ssh.removeHost.confirmNamed", { name: long })} ${t("ssh.removeHost.keepsBackend")} ${stops()}${t("ssh.removeHost.keepsRemoteData")}`;
      await waitFor(() =>
        expect(screen.getByRole("alertdialog").getAttribute("aria-label")).toBe(question),
      );
      const shown = screen.getByRole("alertdialog").querySelector('[data-slot="host-name"]')!;
      expect(shown.textContent).toBe(question);
      expect(shown.className).not.toContain("line-clamp");
      expect(shown.parentElement!.className).not.toContain("line-clamp");

      // Its backend can go first: Settings asks about that, and this question is over.
      const opened: (string | undefined)[] = [];
      const stop = onOpenSettings((page) => opened.push(page));
      fireEvent.click(screen.getByRole("button", { name: t("ssh.removeHost.backendFirst") }));
      stop();
      expect(opened).toEqual(["backends"]);
      expect(useBackendHostRequestStore.getState().request).toEqual({
        ask: "remove",
        hostId: host.id,
      });
      expect(screen.queryByRole("alertdialog")).toBeNull();
    } finally {
      useBackendHostRequestStore.setState({ request: null });
      backendHosts.clear();
      messagesStopFor.hosts = undefined;
    }
  });

  describe("a Host name longer than its row (#4383)", () => {
    const names = ["staging-with-a-long-name.example.com", "staging-with-a-long-name.example.org"];
    const hosts = names.map(
      (name, at): SshHostConfig => ({
        id: `long-${at}`,
        name,
        host: `10.0.1.${at}`,
        port: 22,
        user: "me",
        auth: "auto",
      }),
    );
    /** `element` draws `text` whole, over as many lines as it takes: nothing
     *  in it is cut or fades, and only the few letters around a dot, which any
     *  line has room for, stay on one line. */
    const expectWhole = (element: Element, text: string) => {
      expect(element.textContent).toBe(text);
      expect(element.querySelector('[role="img"]') ?? element).toHaveProperty("ariaLabel", text);
      for (const each of [element, ...element.querySelectorAll("*")]) {
        expect(each.className).not.toMatch(/mask-image|truncate|line-clamp|overflow-hidden/);
        if (/nowrap/.test(each.className)) expect(each.textContent).toMatch(/^[^-]?\.[^-]{1,4}$/);
      }
    };
    /** The pieces of a drawn name that a line breaks between. */
    const pieces = (name: Element) => Array.from(name.children, (piece) => piece.textContent);
    const nameIn = (row: HTMLElement) => row.querySelector('[data-slot="host-name"]')!;

    it("shows whole in the registered list, breaking after its dots and not at its hyphens", async () => {
      useStore.setState({ sshHosts: hosts });
      render(<SshPane />);
      await screen.findByText("~/.ssh/config");

      hosts.forEach((host, at) => {
        const row = document.querySelector<HTMLElement>(`[data-ssh-host="me@${host.host}:22"]`)!;
        expectWhole(nameIn(row), names[at]);
        expect(pieces(nameIn(row))).toEqual(["staging-with-a-long-name.", at ? "example.org" : "example.com"]);
        // The row grows with the name, from the height of one line.
        expect(row.className).toMatch(/(^| )min-h-8( |$)/);
        expect(row.className).not.toMatch(/(^| )h-8( |$)/);
      });
    });

    it("shows whole in the config file's list, registered or not", async () => {
      mocks.sshConfigHosts.mockResolvedValue({
        ...scan,
        files: [{ ...scan.files[0], hosts: names.map((alias, at) => ({ alias, hostName: `10.0.2.${at}` })) }],
      });
      useStore.setState({
        sshHosts: [{ ...sshConfigHostDraft({ alias: names[0], hostName: "10.0.2.0" }, "me"), id: "registered" }],
      });
      render(<SshPane />);
      await screen.findByText("~/.ssh/config");

      names.forEach((name, at) => {
        const row = configRow(`me@10.0.2.${at}:22`);
        expectWhole(nameIn(row), name);
        expect(pieces(nameIn(row))).toEqual(["staging-with-a-long-name.", at ? "example.org" : "example.com"]);
        expect(row.className).not.toMatch(/(^| )h-8( |$)/);
      });
      expect(within(configRow("me@10.0.2.0:22")).getByText(t("ssh.hosts.registered"))).toBeTruthy();
    });

    it("keeps its key mark, fold arrow and Connect on its first line, in that order for Tab and a reader", async () => {
      mocks.sshDureAcceptedKeys.mockResolvedValue([{
        hostId: hosts[0].id, name: names[0], keyType: "ssh-ed25519", fingerprint: "SHA256:abc",
        at: "2026-12-01T00:00:00Z", via: "card", pinnedByProfiles: [],
      }]);
      const project: Project = { id: "p", name: "shop", path: "/srv/shop", kind: "ssh", isRepo: false, sshHostId: hosts[0].id };
      useStore.setState({ sshHosts: hosts, projects: [project] });
      render(<SshPane />);
      const row = document.querySelector<HTMLElement>('[data-ssh-host="me@10.0.1.0:22"]')!;
      await waitFor(() => expect(row.querySelector('[data-slot="ssh-key-mark"]')).toBeTruthy());

      const [keyMark, fold, connect, ...others] = row.querySelectorAll("button");
      expect(others).toEqual([]);
      expect(keyMark.dataset.slot).toBe("ssh-key-mark");
      expect(fold.querySelector("svg")).toBeTruthy();
      expect(connect.textContent).toBe(t("ssh.hosts.connect"));
      // Written as CSS needs it, or Connect stays unseen while it has the focus.
      expect(connect.className).toContain(String.raw`[.group\/ssh:focus-within_:where(&)]:opacity-100`);
      expect(nameIn(row).compareDocumentPosition(keyMark)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
      // One layer over the first line holds all three.
      expect(keyMark.parentElement!.className).toMatch(/(^| )absolute inset-x-0 top-0 .*(^| )h-4( |$)/);
      expect(fold.parentElement).toBe(keyMark.parentElement);
      expect(connect.parentElement).toBe(keyMark.parentElement);
      // The room kept for them adds nothing to the row's text.
      expect(row.textContent).toBe(names[0] + t("ssh.hosts.connect"));
    });

    it("shows whole in the question that removes the Host", async () => {
      useStore.setState({ sshHosts: hosts });
      render(<SshPane />);
      fireEvent.contextMenu(document.querySelector<HTMLElement>('[data-ssh-host="me@10.0.1.1:22"]')!);
      fireEvent.click(await screen.findByRole("menuitem", { name: t("ssh.removeHost.action") }));

      const asked = await screen.findByRole("alertdialog");
      const question = `${t("ssh.removeHost.confirm", { name: names[1] })} ${t("ssh.removeHost.keepsRemoteData")}`;
      expect(asked.getAttribute("aria-label")).toBe(question);
      const shown = asked.firstElementChild!;
      expectWhole(shown, question);
      expect(pieces(shown.querySelector('[data-slot="host-name"]')!).slice(0, 2)).toEqual([
        "'staging-with-a-long-name.",
        "example.org'",
      ]);
    });
  });

  /** 구획은 기본 펼침이다 — 시안이 펼친 상태를 보여준다. 접는 캐럿은 평소
   *  숨어 있다가 hover에서만 보이므로(소유자 결정 2026-08-12), 처음 화면에는
   *  설정 파일 호스트가 그대로 있다. 예전의 "기본 접힘"과 반대 계약이다. */
  it("구획은 기본 펼침이고 라벨을 눌러 접을 수 있다", async () => {
    render(<SshPane />);

    const group = (await screen.findByText("~/.ssh/config")).closest("button")!;
    expect(group.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("gate1")).toBeTruthy();
    expect(screen.getByText("clink")).toBeTruthy();

    fireEvent.click(group);
    expect(group.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByText("gate1")).toBeNull();
  });

  /** 시안 559:39363의 액션 순서는 ChevronDown → (FolderPlus2) → Plus다. 캐럿이
   *  라벨 쪽에 붙는 것은 그것만 이 구획 자체를 여닫기 때문이고, 추가는 목록에
   *  무언가를 더하는 것이라 바깥에 선다. 순서가 뒤집히면 hover 때 캐럿 위치가
   *  구획마다 달라져 눈이 매번 다시 찾는다. */
  it("구획 액션은 캐럿이 안쪽, 추가가 바깥쪽 순이다", async () => {
    render(<SshPane />);

    const label = (await screen.findByText("등록된 호스트")).closest("button")!;
    const row = label.parentElement;
    // The group row is an inset pill on the File tab's SidebarGroupLabel
    // geometry (32px row, 8px padding). The old `-mx-1.5` did the opposite —
    // it cancelled the viewport inset so the row bled to the pane edges.
    expect(row?.className).toContain("h-8");
    expect(row?.className).toContain("px-2");
    expect(row?.className).not.toContain("-mx-");
    // Accessible names: the label button is named by its text, the icon
    // controls by aria-label. None of them carries an OS tooltip (2026-09-09).
    const names = [...(row?.querySelectorAll("button") ?? [])].map(
      (b) => b.getAttribute("aria-label") ?? b.textContent?.trim(),
    );
    expect(names).toEqual(["등록된 호스트", "SSH 호스트 추가"]);
  });

  it("호스트와 SSH 설정이 모두 없어도 추가 액션은 남는다", async () => {
    mocks.sshConfigHosts.mockResolvedValue({ files: [], defaultUser: "me" });
    render(<SshPane />);

    // With nothing registered and no config file, the pane is empty rather
    // than one of its sections, so it takes the whole-pane empty state and the
    // "Registered hosts" label goes with it — a label above centred content is
    // neither shape (2026-09-08). The action still has to be reachable, from
    // the pane header and from the empty state itself.
    const add = await screen.findAllByRole("button", { name: "SSH 호스트 추가" });
    expect(add.length).toBeGreaterThan(0);
    expect(screen.queryByText("등록된 호스트")).toBeNull();
    expect(screen.getByText("등록된 호스트가 없습니다")).toBeTruthy();
  });

  it("빈 호스트 상태는 죽은 텍스트가 아니라 추가 액션을 준다", async () => {
    // 빈 상태 = 실제 동작하는 액션(onboarding-competitor-research 채택 패턴 #3).
    // 같은 화면 위 + 아이콘과 동일한 폼을 연다 — 빈 줄이 다음 행동을 직접 준다.
    mocks.sshConfigHosts.mockResolvedValue({ files: [], defaultUser: "me" });
    render(<SshPane />);

    const empty = await screen.findByRole("status");
    within(empty).getByText("등록된 호스트가 없습니다");
    fireEvent.click(
      within(empty).getByRole("button", { name: "SSH 호스트 추가" }),
    );
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("추가 액션을 누르면 SSH 호스트 폼을 연다", async () => {
    render(<SshPane />);

    // The header's copy comes first in the tree; the group row's hover `+`
    // opens the same form.
    fireEvent.click((await screen.findAllByRole("button", { name: "SSH 호스트 추가" }))[0]);
    expect(screen.getByRole("dialog")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "SSH 호스트 추가" })).toBeTruthy();
  });

  it("Add does not turn a repeated config route into a credential edit", async () => {
    const draft = sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser);
    const existing = {
      ...draft,
      id: sshConfigHostId(draft.sshConfigAlias),
      registrationGeneration: "existing-generation",
    };
    useStore.setState({
      sshHosts: [
        {
          ...existing,
          name: "my gate",
          auth: "password",
          secretId: "credential-1",
        },
      ],
    });
    await writeDurableSshProjection({
      sshHosts: useStore.getState().sshHosts,
    });
    const onClose = vi.fn();

    render(<AddSshHostDialog prefill={draft} onClose={onClose} />);
    fireEvent.click(screen.getByRole("button", { name: "추가" }));

    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(useStore.getState().sshHosts).toEqual([
      expect.objectContaining({
        id: existing.id,
        name: "my gate",
        auth: "password",
        secretId: "credential-1",
      }),
    ]);
    expect(mocks.sshCredentialClaimRetire).not.toHaveBeenCalled();
  });

  it("locks what an SSH config alias decides until the person enters it by hand", async () => {
    const draft = sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser);
    const onClose = vi.fn();
    render(<AddSshHostDialog prefill={draft} onClose={onClose} />);
    const fields = () =>
      ["호스트", "포트", "사용자"].map((name) => screen.getByLabelText<HTMLInputElement>(name));
    expect(fields().map((field) => field.disabled)).toEqual([true, true, true]);
    expect(screen.getByText(/별칭\(gate1\)/)).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByLabelText("표시 이름 (선택)"));

    fireEvent.click(screen.getByRole("button", { name: "직접 입력" }));
    expect(fields().map((field) => field.disabled)).toEqual([false, false, false]);
    expect(document.activeElement).toBe(fields()[0]);
    expect(screen.queryByText(/별칭\(gate1\)/)).toBeNull();

    fireEvent.change(fields()[0], { target: { value: "10.0.0.9" } });
    fireEvent.click(screen.getByRole("button", { name: "추가" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    const [host] = useStore.getState().sshHosts;
    expect(host.host).toBe("10.0.0.9");
    expect(host.sshConfigAlias).toBeUndefined();
  });

  it.each([
    ["address", { host: "10.0.0.8" }],
    ["server at that address", { host: "10.0.0.7", knownHostsName: "site-b" }],
  ])("sends a typed password only to the %s that was shown", async (_, later) => {
    const draft = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      auth: "password" as const,
    };
    const shown = { host: "10.0.0.7", knownHostsName: "site-a" };
    mocks.routeCheck.mockImplementationOnce(leadsTo(shown));
    // The config changes before the person adds the Host.
    mocks.routeCheck.mockImplementation(leadsTo(later));
    const onClose = vi.fn();
    render(<AddSshHostDialog prefill={draft} onClose={onClose} />);
    await waitFor(() =>
      expect(screen.getByLabelText<HTMLInputElement>("호스트").value).toBe("10.0.0.7"),
    );
    fireEvent.change(screen.getByLabelText("비밀번호"), { target: { value: "secret" } });
    fireEvent.click(screen.getByRole("button", { name: "추가" }));
    await screen.findByText(/SSH 호스트가 변경되었습니다/);
    expect(mocks.sshSecretSet).not.toHaveBeenCalled();
    expect(useStore.getState().sshHosts).toEqual([]);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("names the address in use when the alias reaches the same server by another one", async () => {
    const host: SshHostConfig = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      id: "host-gate1",
      registrationGeneration: "generation-1",
    };
    useStore.setState({ sshHosts: [host] });
    await writeDurableSshProjection({ sshHosts: [host] });
    mocks.routeCheck.mockImplementation(leadsTo({ host: "gate.office.example", port: 2200 }, true));
    const onClose = vi.fn();
    render(<AddSshHostDialog existing={host} onClose={onClose} />);
    await screen.findByText(/같은 서버에 다른 주소\(ubuntu@gate\.office\.example:2200\)로/);
    const shown = () => screen.getByLabelText<HTMLInputElement>("호스트").value;
    expect(shown()).toBe("10.0.0.1");

    // A new name keeps the accepted address, and the Host stays the same one.
    fireEvent.change(screen.getByLabelText("표시 이름 (선택)"), { target: { value: "Gate" } });
    fireEvent.click(screen.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(useStore.getState().sshHosts).toEqual([{ ...host, name: "Gate" }]);
  });

  it("asks about another server at the same address by its known_hosts name", async () => {
    const host: SshHostConfig = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      id: "host-gate1",
      registrationGeneration: "generation-1",
      knownHostsName: "site-a",
    };
    useStore.setState({ sshHosts: [host] });
    await writeDurableSshProjection({ sshHosts: [host] });
    mocks.routeCheck.mockImplementation(leadsTo({ knownHostsName: "site-b" }));
    const onClose = vi.fn();
    render(<AddSshHostDialog existing={host} onClose={onClose} />);
    await screen.findByText(/이 주소에서 ‘site-a’ 대신 ‘site-b’ 서버에/);
    expect(useStore.getState().sshHosts).toEqual([host]);

    fireEvent.click(screen.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    const [saved] = useStore.getState().sshHosts;
    expect(saved).toMatchObject({ host: "10.0.0.1", knownHostsName: "site-b" });
    // It is another machine, whatever else is the same.
    expect(saved.registrationGeneration).not.toBe(host.registrationGeneration);
  });

  it("asks about the same address and name reached through another jump host", async () => {
    const host: SshHostConfig = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      id: "host-gate1",
      registrationGeneration: "generation-1",
      knownHostsName: "site",
      routeDigest: "jump-a.files",
    };
    useStore.setState({ sshHosts: [host] });
    await writeDurableSshProjection({ sshHosts: [host] });
    const leads = leadsTo({ knownHostsName: "site", routeDigest: "jump-b.files" });
    mocks.routeCheck.mockImplementation(async (alias: string, saved?: SshHostConfig) => ({
      ...(await leads(alias, saved)),
      routeChange: "jump",
      proxy: { kind: "jump", hops: ["bastion-2", "db-gate"] },
    }));
    const onClose = vi.fn();
    render(<AddSshHostDialog existing={host} onClose={onClose} />);
    const says = t("ssh.hostDialog.aliasViaJump", {
      alias: "gate1",
      route: "ProxyJump bastion-2 → db-gate",
    });
    await screen.findByText(says, { exact: false });
    // The sentence names the route, so the line that names it is left out.
    const named = t("ssh.hostDialog.aliasRoute", { route: "ProxyJump bastion-2 → db-gate" });
    expect(screen.queryByText(named, { exact: false })).toBeNull();
    expect(useStore.getState().sshHosts).toEqual([host]);

    fireEvent.click(screen.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    const [saved] = useStore.getState().sshHosts;
    expect(saved).toMatchObject({ host: "10.0.0.1", routeDigest: "jump-b.files" });
    expect(saved.registrationGeneration).not.toBe(host.registrationGeneration);
  });

  it("takes a password only for the address the alias leads to now", async () => {
    const host: SshHostConfig = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      id: "host-gate1",
      registrationGeneration: "generation-1",
    };
    useStore.setState({ sshHosts: [host] });
    await writeDurableSshProjection({ sshHosts: [host] });
    mocks.routeCheck.mockImplementation(leadsTo({ host: "gate.office.example" }, true));
    const withPassword = (address: string) => {
      const { id: _id, registrationGeneration: _generation, ...fields } = host;
      return updateSshHostCredentialsDurably({
        expected: host,
        next: { ...fields, host: address, auth: "password" },
        password: "secret",
      });
    };
    // The key reached it there. The password would go to another address than the saved one.
    await expect(withPassword(host.host)).rejects.toThrow(/SSH 호스트가 변경되었습니다/);
    expect(mocks.sshSecretSet).not.toHaveBeenCalled();
    await expect(withPassword("gate.office.example")).resolves.toMatchObject({
      host: "gate.office.example",
      auth: "password",
    });
  });

  describe("a saved Host whose alias leads to a new address", () => {
    const saved: SshHostConfig = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      id: "host-gate1",
      registrationGeneration: "generation-1",
      auth: "password",
      secretId: "credential-1",
    };
    const moved = { host: "10.0.0.7", port: 2200, user: "ops" };
    const shown = () =>
      ["호스트", "포트", "사용자"].map(
        (name) => screen.getByLabelText<HTMLInputElement>(name).value,
      );
    const open = async () => {
      useStore.setState({ sshHosts: [saved] });
      await writeDurableSshProjection({ sshHosts: [saved] });
      const onClose = vi.fn();
      render(<AddSshHostDialog existing={saved} onClose={onClose} />);
      return onClose;
    };

    it("shows the new address and saves it only when the person does", async () => {
      mocks.routeCheck.mockImplementation(leadsTo(moved));
      const onClose = await open();
      await screen.findByText(/별칭\(gate1\)이 ubuntu@10\.0\.0\.1:22 대신 이 주소로/);
      expect(shown()).toEqual(["10.0.0.7", "2200", "ops"]);
      expect(mocks.routeCheck).toHaveBeenCalledWith("gate1", expect.objectContaining({ host: "10.0.0.1", auth: "password" }));
      expect(useStore.getState().sshHosts).toEqual([saved]);

      fireEvent.click(screen.getByRole("button", { name: "저장" }));
      await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
      const [host] = useStore.getState().sshHosts;
      expect(host).toMatchObject({ ...moved, sshConfigAlias: "gate1", followsSshConfig: true });
      expect(host.registrationGeneration).not.toBe(saved.registrationGeneration);
      expect(mocks.sshSecretCopy).toHaveBeenCalledWith("credential-1", host.secretId);
    });

    it("saves nothing when the alias moved again since the person saw it", async () => {
      mocks.routeCheck.mockImplementationOnce(leadsTo(moved));
      mocks.routeCheck.mockImplementation(leadsTo({ ...moved, host: "10.0.0.8" }));
      const onClose = await open();
      await screen.findByText(/별칭\(gate1\)이 ubuntu@10\.0\.0\.1:22 대신 이 주소로/);
      fireEvent.click(screen.getByRole("button", { name: "저장" }));
      await screen.findByText(/SSH 호스트가 변경되었습니다/);
      expect(onClose).not.toHaveBeenCalled();
      expect(useStore.getState().sshHosts).toEqual([saved]);
      expect(mocks.sshSecretCopy).not.toHaveBeenCalled();

      // The newer address is shown now, and can be saved.
      await waitFor(() => expect(shown()[0]).toBe("10.0.0.8"));
      fireEvent.click(screen.getByRole("button", { name: "저장" }));
      await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
      expect(useStore.getState().sshHosts[0].host).toBe("10.0.0.8");
    });

    it("starts from the saved address when the person leaves the alias", async () => {
      mocks.routeCheck.mockImplementation(leadsTo(moved));
      const onClose = await open();
      await screen.findByText(/대신 이 주소로/);
      fireEvent.click(screen.getByRole("button", { name: "직접 입력" }));
      expect(shown()).toEqual(["10.0.0.1", "22", "ubuntu"]);
      fireEvent.click(screen.getByRole("button", { name: "저장" }));
      await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
      expect(useStore.getState().sshHosts[0]).toMatchObject({ host: "10.0.0.1", user: "ubuntu" });
      expect(useStore.getState().sshHosts[0].followsSshConfig).toBeUndefined();
    });

    it("says why an alias cannot be followed and still lets the Host leave it", async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      mocks.routeRead.mockResolvedValue({ kind: "lost", detail: "`ssh -G gate1` names the host gate1" });
      const lost = t("ssh.hostDialog.aliasLost", { alias: "gate1" });
      const onClose = await open();
      await screen.findByText(lost);
      expect(shown()).toEqual(["10.0.0.1", "22", "ubuntu"]);

      fireEvent.click(screen.getByRole("button", { name: "직접 입력" }));
      expect(screen.queryByText(lost)).toBeNull();
      warn.mockRestore();
      fireEvent.click(screen.getByRole("button", { name: "저장" }));
      await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
      expect(useStore.getState().sshHosts[0].followsSshConfig).toBeUndefined();
    });
  });

  it("credential failure preserves a same-ID Host successor that acquired a Project", async () => {
    const draft = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      auth: "password" as const,
    };
    const successorId = sshConfigHostId(draft.sshConfigAlias);
    mocks.sshSecretSet.mockImplementation(async () => {
      useStore.setState({
        sshHosts: [
          {
            ...draft,
            id: successorId,
            registrationGeneration: "successor-generation",
            host: "successor.example.test",
          },
        ],
        projects: [
          {
            id: "project-successor",
            name: "Successor",
            path: "/srv/successor",
            kind: "ssh",
            sshHostId: successorId,
            isRepo: true,
          },
        ],
      });
      await writeDurableSshProjection({
        sshHosts: useStore.getState().sshHosts,
        projects: useStore.getState().projects,
      });
      throw new Error("credential save failed");
    });

    render(<AddSshHostDialog prefill={draft} onClose={vi.fn()} />);
    fireEvent.change(screen.getByLabelText("비밀번호"), {
      target: { value: "secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "추가" }));

    await screen.findByText("credential save failed");
    expect(useStore.getState().sshHosts).toEqual([
      expect.objectContaining({
        id: successorId,
        host: "successor.example.test",
      }),
    ]);
    expect(useStore.getState().projects).toEqual([
      expect.objectContaining({
        id: "project-successor",
        sshHostId: successorId,
      }),
    ]);
  });

  it("retires a completed credential when the same config route wins during I/O", async () => {
    const draft = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      auth: "password" as const,
    };
    const onClose = vi.fn();
    const successorId = sshConfigHostId(draft.sshConfigAlias);
    mocks.sshSecretSet.mockImplementation(async () => {
      useStore.setState({
        sshHosts: [
          {
            ...draft,
            id: successorId,
            registrationGeneration: "successor-generation",
            host: "successor.example.test",
          },
        ],
      });
      await writeDurableSshProjection({
        sshHosts: useStore.getState().sshHosts,
      });
    });

    render(<AddSshHostDialog prefill={draft} onClose={onClose} />);
    fireEvent.change(screen.getByLabelText("비밀번호"), {
      target: { value: "secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "추가" }));

    await waitFor(() => expect(mocks.sshCredentialClaimRetire).toHaveBeenCalledOnce());
    const writtenSecretId = mocks.sshSecretSet.mock.calls[0]?.[0];
    expect(writtenSecretId).toMatch(/^ssh-[A-Za-z0-9_-]{32}$/);
    expect(mocks.sshCredentialClaimRetire).toHaveBeenCalledWith([
      expect.objectContaining({ id: writtenSecretId, hostId: successorId }),
    ]);
    const [successor] = useStore.getState().sshHosts;
    expect(successor).toEqual(
      expect.objectContaining({
        id: successorId,
        registrationGeneration: "successor-generation",
        host: "successor.example.test",
      }),
    );
    expect(successor.secretId).toBeUndefined();
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("does not leave an incomplete config registration when credential setup fails", async () => {
    const draft = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      auth: "password" as const,
    };
    mocks.sshSecretSet.mockRejectedValueOnce(new Error("credential save failed"));

    render(<AddSshHostDialog prefill={draft} onClose={vi.fn()} />);
    fireEvent.change(screen.getByLabelText("비밀번호"), {
      target: { value: "secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "추가" }));

    await screen.findByText("credential save failed");
    expect(useStore.getState().sshHosts).toEqual([]);
  });

  it("refuses a detected host whose route the app cannot follow, before saving it", async () => {
    const { message } = await import("@tauri-apps/plugin-dialog");
    // The rows read nothing, so the one refusal below is the click's.
    mocks.routeRead.mockResolvedValue(undefined);
    mocks.routeCheck.mockRejectedValueOnce(
      new Error("it connects through ProxyJump bastion, which Dure cannot follow on this platform yet"),
    );
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    fireEvent.click(
      within(configRow("ubuntu@10.0.0.1:22")).getByRole("button", {
        name: "연결",
      }),
    );

    await waitFor(() => expect(message).toHaveBeenCalledTimes(1));
    expect(String(vi.mocked(message).mock.calls[0][0])).toContain("ProxyJump bastion");
    expect(mocks.routeCheck).toHaveBeenCalledWith("gate1");
    expect(useStore.getState().sshHosts).toEqual([]);
    expect(mocks.openTerminalPanel).not.toHaveBeenCalled();
  });

  it("names where each alias goes before it is clicked, and says which this computer can't follow", async () => {
    const bastion = { kind: "jump", hops: ["bastion", "second"] } as const;
    const gate1 = { host: "10.0.0.1", port: 22, user: "ubuntu", knownHostsName: "gate1" };
    mocks.routeRead.mockImplementation(async (alias: string) =>
      alias === "gate1"
        ? { kind: "follows", destination: { address: gate1, accepted: true, proxy: bastion } }
        : {
            kind: "refused",
            address: { host: "clink.internal", port: 22, user: "me" },
            proxy: { kind: "command" },
            detail: "it connects through ProxyCommand",
          },
    );
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");
    const via = (route: string) => t("ssh.aliasRoute.via", { route });

    const gate = configRow("ubuntu@10.0.0.1:22");
    await waitFor(() => expect(routeLine(gate)).toBe(via("ProxyJump bastion → second")));
    expect(within(gate).getByRole("button", { name: t("ssh.hosts.connect") })).toBeTruthy();
    expect(within(gate).queryByText(t("ssh.aliasRoute.unsupported"))).toBeNull();

    // `ssh -G` resolves another address than the config file's block gives.
    const clink = configRow("me@clink.example.com:22");
    await waitFor(() => expect(routeLine(clink)).toBe(`me@clink.internal:22 ${via("ProxyCommand")}`));
    // The reason is in its tooltip, which keyboard focus opens too.
    expect(within(clink).getByRole("button", { name: t("ssh.aliasRoute.unsupported") })).toBeTruthy();
    expect(within(clink).queryByRole("button", { name: t("ssh.hosts.connect") })).toBeNull();
    expect(mocks.routeRead.mock.calls.map(([alias]) => alias).sort()).toEqual(["clink", "gate1"]);
  });

  it("compares where an alias goes with its registered Host, not the config file's block", async () => {
    // Registered where the alias led then: a Match block the scan can't read.
    const host: SshHostConfig = {
      ...sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser),
      id: "host-gate1",
      host: "10.0.0.9",
    };
    useStore.setState({ sshHosts: [host] });
    const reached = (address: string) => ({
      kind: "follows",
      destination: {
        address: { host: address, port: 22, user: "ubuntu" },
        accepted: true,
        proxy: null,
      },
    });
    mocks.routeRead.mockImplementation(async (alias: string) =>
      alias === "gate1" ? reached("10.0.0.9") : undefined,
    );
    const { unmount } = render(<SshPane />);
    await screen.findByText("~/.ssh/config");
    const row = () => configRow("ubuntu@10.0.0.1:22");
    await waitFor(() => expect(mocks.routeRead).toHaveBeenCalledWith("gate1"));
    // Let the answer land before looking for what it would add.
    await act(async () => {});
    expect(within(row()).getByText(t("ssh.hosts.registered"))).toBeTruthy();
    expect(row().textContent).not.toContain("10.0.0.9");
    unmount();

    // The alias has moved since.
    mocks.routeRead.mockImplementation(async (alias: string) =>
      alias === "gate1" ? reached("10.0.0.7") : undefined,
    );
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");
    await waitFor(() => expect(routeLine(row())).toBe("ubuntu@10.0.0.7:22"));
  });

  it("names the route an alias goes through in the Host dialog", async () => {
    const draft = sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser);
    mocks.routeCheck.mockResolvedValue({
      address: { host: "10.0.0.1", port: 22, user: "ubuntu" },
      accepted: true,
      proxy: { kind: "jump", hops: ["bastion", "second"] },
    });
    render(<AddSshHostDialog prefill={draft} onClose={vi.fn()} />);
    const sentence = t("ssh.hostDialog.aliasRoute", { route: "ProxyJump bastion → second" });
    await screen.findByText((_, element) => element?.tagName === "P" && (element.textContent ?? "").includes(sentence));
  });

  it("says under the route why Add Host can't take an alias this computer can't follow", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const draft = sshConfigHostDraft(scan.files[0].hosts[0], scan.defaultUser);
    mocks.routeRead.mockResolvedValue({
      kind: "refused",
      address: { host: "10.0.0.1", port: 22, user: "ubuntu" },
      proxy: { kind: "command" },
      detail: "it connects through ProxyCommand",
    });
    render(<AddSshHostDialog prefill={draft} onClose={vi.fn()} />);
    const reason = t("ssh.hostDialog.aliasUnsupported", { alias: "gate1", route: "ProxyCommand" });
    const shown = await screen.findByText(reason);
    // Secondary text in the alias's own lines, after the route, and no error.
    expect(shown.closest("p")?.textContent).toContain(
      t("ssh.hostDialog.aliasRoute", { route: "ProxyCommand" }),
    );
    expect(screen.queryByRole("alert")).toBeNull();
    const add = screen.getByRole("button", { name: "추가" });
    expect(add).toHaveProperty("disabled", true);

    fireEvent.click(screen.getByRole("button", { name: "직접 입력" }));
    expect(screen.queryByText(reason)).toBeNull();
    expect(add).toHaveProperty("disabled", false);
    warn.mockRestore();
  });

  it("설정 파일 호스트를 등록 목록에 떨어뜨리면 등록된다", async () => {
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    const source = configRow("ubuntu@10.0.0.1:22");
    const target = screen.getByText("등록된 호스트");
    const dataTransfer = makeDataTransfer();

    fireEvent.dragStart(source, { dataTransfer });
    expect(dataTransfer.getData(SSH_CONFIG_HOST_DRAG_TYPE)).not.toBe("");
    fireEvent.dragOver(target, { dataTransfer });
    fireEvent.drop(target, { dataTransfer });

    await waitFor(() =>
      expect(
        useStore.getState().sshHosts.map((h) => ({
          name: h.name,
          sshConfigAlias: h.sshConfigAlias,
          host: h.host,
          port: h.port,
          user: h.user,
          auth: h.auth,
        })),
      ).toEqual([
        {
          name: "gate1",
          sshConfigAlias: "gate1",
          host: "10.0.0.1",
          port: 22,
          user: "ubuntu",
          auth: "auto",
        },
      ]),
    );
  });

  it("HMR 전 세대의 SSH drag MIME은 입력으로만 계속 받는다", async () => {
    render(<SshPane />);
    await screen.findByText("등록된 호스트");
    const dataTransfer = makeDataTransfer();
    dataTransfer.setData(
      "hebbian/ssh-config-host",
      JSON.stringify({
        name: "legacy",
        host: "legacy.example.com",
        port: 22,
        user: "me",
        auth: "auto",
      }),
    );

    const target = screen.getByText("등록된 호스트");
    fireEvent.dragOver(target, { dataTransfer });
    fireEvent.drop(target, { dataTransfer });

    await waitFor(() =>
      expect(useStore.getState().sshHosts.map((host) => host.name)).toEqual([
        "legacy",
      ]),
    );
    expect(dataTransfer.getData(SSH_CONFIG_HOST_DRAG_TYPE)).toBe("");
  });

  it("User가 없는 호스트는 로컬 사용자명으로 등록된다", async () => {
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    const dataTransfer = makeDataTransfer();
    fireEvent.dragStart(configRow("me@clink.example.com:22"), { dataTransfer });
    fireEvent.drop(screen.getByText("등록된 호스트"), { dataTransfer });

    await waitFor(() =>
      expect(useStore.getState().sshHosts.map((h) => h.user)).toEqual(["me"]),
    );
  });

  it("같은 호스트를 두 번 떨어뜨려도 중복 등록되지 않는다", async () => {
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    const target = screen.getByText("등록된 호스트");
    for (let i = 0; i < 2; i++) {
      const dataTransfer = makeDataTransfer();
      fireEvent.dragStart(configRow("ubuntu@10.0.0.1:22"), { dataTransfer });
      fireEvent.drop(target, { dataTransfer });
    }

    await waitFor(() => {
      expect(useStore.getState().sshHosts).toHaveLength(1);
      expect(screen.getByText("등록됨")).toBeTruthy();
    });
  });

  it("우리 페이로드가 아닌 드롭은 무시한다", async () => {
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    const dataTransfer = makeDataTransfer();
    dataTransfer.setData("text/plain", "/some/dragged/file");
    fireEvent.drop(screen.getByText("등록된 호스트"), { dataTransfer });

    expect(useStore.getState().sshHosts).toEqual([]);
  });

  it("a registered Host's menu opens its Ports where the app forwards ports", async () => {
    const host: SshHostConfig = {
      id: "saved-host",
      name: "Saved server",
      host: "saved.example.com",
      port: 22,
      user: "me",
      auth: "auto",
    };
    useStore.setState({ sshHosts: [host] });
    const row = () =>
      document.querySelector<HTMLElement>('[data-ssh-host="me@saved.example.com:22"]')!;

    const { unmount } = render(<SshPane />);
    await screen.findByText("~/.ssh/config");
    fireEvent.contextMenu(row());
    await screen.findByText("SSH 터미널 열기");
    expect(screen.queryByText("포트…")).toBeNull();
    unmount();

    mocks.remotePortsSupported.mockResolvedValue(true);
    render(<SshPane />);
    await waitFor(() => expect(mocks.remotePortsSupported).toHaveBeenCalled());
    fireEvent.contextMenu(row());
    fireEvent.click(await screen.findByText("포트…"));
    expect(await screen.findByRole("dialog")).toBeTruthy();
    expect(screen.getByText("Saved server의 포트")).toBeTruthy();
  });

  it("우클릭 메뉴에서 터미널을 열지 않고 등록만 할 수 있다", async () => {
    render(<SshPane />);
    await screen.findByText("~/.ssh/config");

    fireEvent.contextMenu(configRow("ubuntu@10.0.0.1:22"));
    const item = await screen.findByText("등록된 호스트에 추가");
    fireEvent.click(item);

    await waitFor(() =>
      expect(useStore.getState().sshHosts.map((h) => h.name)).toEqual(["gate1"]),
    );
    expect(mocks.openTerminalPanel).not.toHaveBeenCalled();
  });
});
