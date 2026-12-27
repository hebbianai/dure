import { useEffect, useId, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { ArrowLeft, ChevronUp, FileText, Folder, FolderOpen } from "lucide-react";
import type { Project, SshHostConfig } from "@/types";
import { browseRemoteDirectory, sshConfigHosts } from "@/lib/ipc";
import {
  normalizeSshConfigAlias,
  sameSshHostAddress,
  type SshConfigHostDraft,
  sshConfigHostDraft,
  sshConfigRoute,
  sshHostAddressText,
} from "@/lib/ssh/sshConfigRegistration";
import {
  createSshHostDurably,
  sshHostKeyPlaceChanged,
  updateSshHostCredentialsDurably,
} from "@/lib/ssh/sshCredentialLifecycle";
import { useDureAcceptedKeys } from "@/lib/ssh/dureAcceptedKeys";
import { sshHostSecretId } from "@/lib/ssh/sshCredentialClaim";
import { parseSshPort } from "@/lib/ssh/sshPort";
import {
  readSshConfigAliasRoute,
  type SshAliasDestination,
  type SshAliasRoute,
  type SshRouteChange,
  sshAliasChange,
  sshAliasProxyName,
  sshAliasReach,
  unfollowableAlias,
} from "@/lib/ssh/sshConfigAliasRoute";
import { registerSshConfigHostDurably } from "@/lib/ssh/sshConfigRouteLifecycle";
import { errorMessage } from "@/lib/payloadGuards";
import { remoteDirectoryInput, remoteDirectoryParent, remoteDirectoryQuery } from "@/lib/ssh/remoteDirectoryBrowser";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { askBackendSetup } from "@/lib/platform/backendActions";
import { hostsCanHaveBackends } from "@/lib/platform/backendHostRows";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { Badge } from "@/components/ui/badge";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import { UntrustedProjectDialog } from "@/components/ssh/UntrustedProjectDialog";
import { ErrorText } from "@/components/ui/error-text";
import type { UntrustedProject } from "@/lib/spaces/projectAdd";
import { cn } from "@/lib/utils";
import { t } from "@/lib/i18n";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { FormField } from "@/components/common/FormField";
import {
  useAddRemoteProjectDialogState,
} from "@/components/ssh/useSshHostDialogsState";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

// ---------- add / edit ssh host dialog ----------

/** What the dialog says when only the way to the saved server changed: the
 *  ProxyJump by its hops, the rest by what kind of change it is. One that
 *  names the proxy already stands for the line that names the route. */
const ROUTE_CHANGE_SAYS: Record<
  SshRouteChange,
  {
    readonly says: (alias: string, proxy: SshAliasDestination["proxy"]) => string;
    readonly namesProxy: boolean;
  }
> = {
  jump: {
    says: (alias, proxy) =>
      t("ssh.hostDialog.aliasViaJump", {
        alias,
        route: proxy ? sshAliasProxyName(proxy) : "ProxyJump",
      }),
    namesProxy: true,
  },
  command: {
    says: (alias) => t("ssh.hostDialog.aliasViaCommand", { alias }),
    namesProxy: true,
  },
  direct: {
    says: (alias) => t("ssh.hostDialog.aliasDirect", { alias }),
    namesProxy: false,
  },
  knownHostsFiles: {
    says: (alias) => t("ssh.hostDialog.aliasKnownHostsFile", { alias }),
    namesProxy: false,
  },
};

/** 불러오기 목록 한 줄 — 어느 설정 파일에서 왔는지까지 보여준다. */
type SshConfigOption = { key: string; label: string; draft: SshConfigHostDraft };

export function AddSshHostDialog({
  existing,
  prefill,
  onClose,
}: {
  existing?: SshHostConfig;
  /** 설정 파일에서 온 초안으로 폼을 채운 채 연다(등록 전이라 id가 없다). */
  prefill?: SshConfigHostDraft;
  onClose: () => void;
}) {
  const seed = existing ?? prefill;
  const [name, setName] = useState(seed?.name ?? "");
  // Where the Host came from, and whether it follows that alias.
  const [source, setSource] = useState<
    Pick<SshHostConfig, "sshConfigAlias" | "followsSshConfig">
  >({
    sshConfigAlias: normalizeSshConfigAlias(seed?.sshConfigAlias),
    followsSshConfig: seed?.followsSshConfig,
  });
  const [host, setHost] = useState(seed?.host ?? "");
  const [port, setPort] = useState(String(seed?.port ?? 22));
  const [user, setUser] = useState(seed?.user ?? "");
  const [auth, setAuth] = useState<SshHostConfig["auth"]>(seed?.auth ?? "auto");
  const [password, setPassword] = useState("");
  const [keyPath, setKeyPath] = useState(seed?.keyPath ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Off until installs are smaller and agents isolated (#1949 slices 6, 9).
  const [setUpBackend, setSetUpBackend] = useState(false);
  const [configOptions, setConfigOptions] = useState<SshConfigOption[]>([]);
  const [configPick, setConfigPick] = useState("");
  const hostInput = useRef<HTMLInputElement>(null);
  // OpenSSH takes these three from the alias on every connection, so a value
  // typed here would be ignored.
  const alias = sshConfigRoute(source).sshConfigAlias;
  const following =
    alias !== undefined && existing && sshConfigRoute(existing).sshConfigAlias === alias
      ? existing
      : undefined;
  // Where the alias goes now, and why connections can't, where they can't.
  const [aliasRoute, setAliasRoute] = useState<{
    route: SshAliasRoute;
    refusal?: string;
  }>();
  const aliasNow =
    aliasRoute?.route.kind === "follows" ? aliasRoute.route.destination : undefined;
  const aliasProxy = sshAliasReach(aliasRoute?.route)?.proxy;
  // A route this computer can't take is said under the route, before Add.
  const aliasRefused =
    aliasRoute?.route.kind === "refused" ? aliasRoute.refusal : undefined;
  // Which machine the alias led to, and how it reached it.
  const [aliasPlace, setAliasPlace] = useState<
    Pick<SshHostConfig, "knownHostsName" | "routeDigest">
  >({ knownHostsName: seed?.knownHostsName, routeDigest: seed?.routeDigest });
  const [failedSaves, setFailedSaves] = useState(0);
  const acceptedKeys = useDureAcceptedKeys(existing !== undefined);

  // A new Host is saved with the address the alias leads to. A saved one keeps
  // the address the person accepted while the alias reaches the same machine.
  // Otherwise connections wait until the new one has been saved here. A save
  // that failed may have found it changed again.
  useEffect(() => {
    setAliasRoute(undefined);
    if (alias === undefined) return;
    let disposed = false;
    void readSshConfigAliasRoute(alias, following && { ...following, auth }).then(
      (route) => {
        if (disposed || !route) return;
        if (route.kind !== "follows") {
          const refusal = unfollowableAlias(alias, route).message;
          setAliasRoute({ route, refusal });
          if (route.kind !== "refused") setError(refusal);
          return;
        }
        const now = route.destination;
        const shown = following && now.accepted ? following : now.address;
        setAliasRoute({ route });
        setAliasPlace({
          knownHostsName: shown.knownHostsName,
          routeDigest: shown.routeDigest,
        });
        setHost(shown.host);
        setPort(String(shown.port));
        setUser(shown.user);
      },
    );
    return () => {
      disposed = true;
    };
  }, [alias, following, auth, configPick, failedSaves]);
  // Select triggers cannot receive FormField's auto-generated id (the Radix
  // root renders no DOM), so those rows wire htmlFor to explicit trigger ids.
  const fieldId = useId();

  // 추가할 때만 ~/.ssh/config 를 읽어 불러오기 목록을 만든다 — 편집 중에 덮어쓰면
  // 저장된 값을 잃는다. 읽기 전용이라 실패하면 목록만 안 보이면 된다.
  useEffect(() => {
    if (existing) return;
    let disposed = false;
    void sshConfigHosts()
      .then((scan) => {
        if (disposed) return;
        setConfigOptions(
          scan.files.flatMap((file) =>
            file.hosts.map((h, i) => ({
              key: `${file.path}::${i}::${h.alias}`,
              label: `${h.alias} — ${file.displayPath}`,
              draft: sshConfigHostDraft(h, scan.defaultUser),
            })),
          ),
        );
      })
      .catch(() => {});
    return () => {
      disposed = true;
    };
  }, [existing]);

  /** 고른 호스트로 폼을 채운다. 주소·포트·계정은 별칭이 정하므로 잠긴다. */
  const applyConfigHost = (key: string) => {
    const picked = configOptions.find((o) => o.key === key);
    if (!picked) return;
    setConfigPick(key);
    setError(null);
    setName(picked.draft.name);
    setSource({
      sshConfigAlias: picked.draft.sshConfigAlias,
      followsSshConfig: picked.draft.followsSshConfig,
    });
    setHost(picked.draft.host);
    setPort(String(picked.draft.port));
    setUser(picked.draft.user);
    setAuth(picked.draft.auth);
    setKeyPath(picked.draft.keyPath ?? "");
  };

  /** Leaves the alias: the Host is dialled at the address typed here. A saved
   *  one starts from its saved address, which its credentials belong to. */
  const enterByHand = () => {
    flushSync(() => {
      if (existing) {
        setHost(existing.host);
        setPort(String(existing.port));
        setUser(existing.user);
      }
      setSource({});
      setConfigPick("");
      setError(null);
    });
    hostInput.current?.focus();
  };

  // A malformed port is refused where it was typed rather than coerced on the
  // way out — the old `parseInt(port, 10) || 22` saved 22 for "abc" and for
  // "0", and stored 99999 and -5 as written (owner report 2026-09-08).
  const parsedPort = parseSshPort(port);

  // What changed where the saved Host's alias leads, while connections wait.
  const aliasChange =
    following && aliasNow && !aliasNow.accepted
      ? sshAliasChange(following, aliasNow)
      : undefined;
  const routeChange =
    aliasChange === "address" || aliasChange === "name" ? undefined : aliasChange;
  const proxyNamed = routeChange !== undefined && ROUTE_CHANGE_SAYS[routeChange].namesProxy;

  const aliasSays = () => {
    if (!alias || !following || !aliasNow || !aliasChange) {
      return t("ssh.hostDialog.aliasDecides", { alias: alias ?? "" });
    }
    const previous = sshHostAddressText(following);
    if (aliasChange === "address") return t("ssh.hostDialog.aliasMoved", { alias, previous });
    if (aliasChange === "name") {
      return t("ssh.hostDialog.aliasRenamed", {
        alias,
        name: aliasNow.address.knownHostsName ?? previous,
        previous: following.knownHostsName ?? previous,
      });
    }
    return ROUTE_CHANGE_SAYS[aliasChange].says(alias, aliasNow.proxy);
  };

  // Saving another place takes back the key accepted in Dure for this Host.
  const movesAcceptedKey =
    existing !== undefined &&
    acceptedKeys.has(existing.id) &&
    parsedPort.ok &&
    sshHostKeyPlaceChanged({
      expected: existing,
      next: {
        ...existing,
        ...source,
        knownHostsName: alias !== undefined ? aliasPlace.knownHostsName : undefined,
        host: host.trim(),
        port: parsedPort.port,
        user: user.trim(),
      },
    });

  // A new Host can have a backend set up, unless it signs in with a
  // password, which only this app holds.
  const offersBackend = !existing && auth !== "password" && hostsCanHaveBackends();

  const submit = async () => {
    if (!host.trim() || !user.trim() || !parsedPort.ok) return;
    setBusy(true);
    setError(null);
    const data = {
      name: name.trim() || `${user.trim()}@${host.trim()}`,
      ...source,
      ...(alias !== undefined && aliasPlace),
      host: host.trim(),
      port: parsedPort.port,
      user: user.trim(),
      auth,
      keyPath: auth === "key" ? keyPath : undefined,
    };
    try {
      if (!existing && auth === "password" && !password) {
        throw new Error(t("ssh.hostDialog.passwordRequired"));
      }
      if (existing) {
        await updateSshHostCredentialsDurably({
          expected: existing,
          next: data,
          password,
        });
      } else {
        const { host: added } = alias
          ? await registerSshConfigHostDurably({
              ...data,
              sshConfigAlias: alias,
              followsSshConfig: true,
            }, password)
          : await createSshHostDurably(data, password);
        // Settings → Backends asks before it installs anything.
        if (offersBackend && setUpBackend) {
          askBackendSetup(added.id);
          openSettingsPage("backends");
        }
      }
      onClose();
    } catch (submitError) {
      setError(errorMessage(submitError));
      setFailedSaves((count) => count + 1);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent
        dismiss="none"
        className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{existing ? t("ssh.hostDialog.editTitle") : t("common.addSshHost")}</DialogTitle>
          <DialogDescription>
            {t("ssh.projectBrowser.sessionPersistenceNote")}
          </DialogDescription>
        </DialogHeader>
        {/* 16px between fields (Figma 17375:198691, spacing/4). No padding of
            its own — the dialog's own 16px block gap already separates this
            form from the header and the footer. */}
        <div className="grid gap-4">
          {configOptions.length > 0 && (
            <FormField
              label={t("ssh.hostDialog.importFromConfig")}
              htmlFor={`${fieldId}-config`}
            >
              <Select value={configPick} onValueChange={applyConfigHost}>
                <SelectTrigger id={`${fieldId}-config`}>
                  <SelectValue placeholder={t("ssh.hostDialog.chooseConfigHost")} />
                </SelectTrigger>
                <SelectContent>
                  {configOptions.map((o) => (
                    <SelectItem key={o.key} value={o.key}>
                      {o.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </FormField>
          )}
          <div className="grid grid-cols-3 gap-2">
            <FormField className="col-span-2" label={t("common.host")}>
              <Input
                ref={hostInput}
                value={host}
                onChange={(e) => setHost(e.target.value)}
                placeholder="example.com"
                disabled={alias !== undefined}
              />
            </FormField>
            <FormField
              label={t("ssh.hostDialog.port")}
              error={parsedPort.ok ? undefined : t("ssh.hostDialog.portInvalid")}
            >
              <Input
                value={port}
                onChange={(e) => setPort(e.target.value)}
                placeholder="22"
                inputMode="numeric"
                disabled={alias !== undefined}
                aria-invalid={parsedPort.ok ? undefined : true}
              />
            </FormField>
          </div>
          <FormField
            label={t("common.user")}
            description={
              alias && (
                <>
                  {aliasSays()}{" "}
                  {aliasProxy && !proxyNamed && (
                    <>
                      {t("ssh.hostDialog.aliasRoute", {
                        route: sshAliasProxyName(aliasProxy),
                      })}{" "}
                    </>
                  )}
                  {aliasRefused && <span className="my-1 block">{aliasRefused}</span>}
                  {following &&
                    aliasNow?.accepted &&
                    !sameSshHostAddress(aliasNow.address, following) && (
                      <>
                        {t("ssh.hostDialog.aliasReaches", {
                          address: sshHostAddressText(aliasNow.address),
                        })}{" "}
                      </>
                    )}
                  <Button
                    type="button"
                    variant="link"
                    className="h-auto p-0 text-[11px] font-normal"
                    onClick={enterByHand}
                  >
                    {t("ssh.hostDialog.enterByHand")}
                  </Button>
                </>
              )
            }
          >
            <Input
              value={user}
              onChange={(e) => setUser(e.target.value)}
              placeholder="ubuntu"
              disabled={alias !== undefined}
            />
          </FormField>
          <FormField label={t("ssh.hostDialog.displayName")}>
            <Input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t("ssh.hostDialog.displayNamePlaceholder")}
              // The first field a person can change while the alias holds the
              // ones above; otherwise the dialog would open on leaving it.
              autoFocus={alias !== undefined}
            />
          </FormField>
          <FormField label={t("ssh.hostDialog.auth")} htmlFor={`${fieldId}-auth`}>
            <Select value={auth} onValueChange={(v) => setAuth(v as SshHostConfig["auth"])}>
              <SelectTrigger id={`${fieldId}-auth`}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="auto">{t("ssh.hostDialog.authAuto")}</SelectItem>
                <SelectItem value="key">{t("ssh.hostDialog.authKeyFile")}</SelectItem>
                <SelectItem value="password">{t("ssh.hostDialog.password")}</SelectItem>
              </SelectContent>
            </Select>
          </FormField>
          {auth === "password" && (
            <FormField label={t("ssh.hostDialog.password")}>
              <Input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={
                  sshHostSecretId(existing) || existing?.password
                    ? t("ssh.hostDialog.passwordKeepHint")
                    : undefined
                }
              />
            </FormField>
          )}
          {auth === "key" && (
            <FormField
              label={t("ssh.hostDialog.keyFilePath")}
              htmlFor={`${fieldId}-key`}
              description={t("ssh.hostDialog.keyFilePathHint")}
            >
              <div className="flex gap-1.5">
                <Input
                  id={`${fieldId}-key`}
                  value={keyPath}
                  onChange={(e) => setKeyPath(e.target.value)}
                  placeholder="~/.ssh/id_ed25519"
                />
                <Button
                  type="button"
                  variant="secondary"
                  size="icon"
                  className="shrink-0"
                  title={t("ssh.hostDialog.chooseFile")}
                  onClick={async () => {
                    const picked = await openFileDialog({
                      multiple: false,
                      directory: false,
                      title: t("ssh.hostDialog.chooseKeyFile"),
                    });
                    if (typeof picked === "string") setKeyPath(picked);
                  }}
                >
                  <FolderOpen className="size-4" />
                </Button>
              </div>
            </FormField>
          )}
          {offersBackend && (
            <div className="flex items-start justify-between gap-4">
              <label htmlFor={`${fieldId}-backend`} className="flex min-w-0 flex-col gap-0.5">
                <span className="text-xs font-medium text-foreground">
                  {t("ssh.hostDialog.setupBackend")}
                </span>
                <span className="text-meta text-muted-foreground">
                  {t("ssh.hostDialog.setupBackendHint")}
                </span>
              </label>
              <Switch
                id={`${fieldId}-backend`}
                size="sm"
                className="mt-0.5"
                checked={setUpBackend}
                onCheckedChange={setSetUpBackend}
              />
            </div>
          )}
          {movesAcceptedKey && (
            <p className="text-meta text-muted-foreground">
              {t("ssh.hostDialog.forgetsKey")}
            </p>
          )}
          {error && <ErrorText>{error}</ErrorText>}
        </div>
        <DialogActionFooter
          cancelLabel={t("common.cancel")}
          onCancel={onClose}
          confirmLabel={existing ? t("common.save") : t("common.add")}
          busyLabel={t("common.saving")}
          busy={busy}
          disabled={
            !host.trim() || !user.trim() || !parsedPort.ok || aliasRefused !== undefined
          }
          onConfirm={() => void submit()}
        />
      </DialogContent>
    </Dialog>
  );
}

// ---------- remote folder browser (원격 프로젝트 열기) ----------

export function AddRemoteProjectDialog({
  hostId,
  onClose,
  onLeave,
  onResolved,
  onChoosePath,
}: {
  hostId: string;
  onClose: () => void;
  /** Closes every dialog, to show a terminal or Settings opened from here. Omit it where a
   *  form underneath would lose what was filled in. */
  onLeave?: () => void;
  /** 지정 시 선택한 폴더로 프로젝트를 확보(재사용/등록)해 넘긴다 — 원격
   *  디렉토리 브라우저를 다른 흐름(워크트리 에이전트)에서 재사용하는 경로. */
  onResolved?: (project: Project) => void;
  /** Choose a folder without registering it; New registers only on Send. */
  onChoosePath?: (path: string, isRepo: boolean) => void;
}) {
  const { addServerProject, host } = useAddRemoteProjectDialogState(hostId);
  const [path, setPath] = useState<string>(""); // 현재 로드된 디렉토리
  const [input, setInput] = useState<string>(""); // 입력칸 텍스트 (경로+조각)
  const [dirs, setDirs] = useState<string[]>([]);
  const [files, setFiles] = useState<string[]>([]);
  const [isRepo, setIsRepo] = useState(false);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<{
    operation: "browse" | "open";
    message: string;
    /** What was asked for, to ask for it again: not the last folder that loaded. */
    asked?: { target: string | undefined; syncInput: boolean };
  } | null>(null);
  const [history, setHistory] = useState<string[]>([]); // 방문 이력 (뒤로가기)
  const [added, setAdded] = useState<{ project: Project; untrusted: UntrustedProject } | null>(null);

  const request = useRef(0);
  const pendingInput = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const { fragment: frag } = remoteDirectoryQuery(input, path);

  // Every navigation owns its result, including the debounce interval before I/O.
  const browse = async (target: string | undefined, syncInput: boolean, generation = ++request.current) => {
    if (!host) return;
    clearTimeout(pendingInput.current);
    setLoading(true);
    setError(null);
    try {
      const result = await browseRemoteDirectory(host, target);
      if (generation !== request.current) return;
      setPath(result.path);
      if (syncInput) setInput(remoteDirectoryInput(result.path));
      setIsRepo(result.isRepo);
      const entries = result.entries.filter((entry) => !entry.name.startsWith("."));
      setDirs(entries.filter((entry) => entry.isDir).map((entry) => entry.name));
      setFiles(entries.filter((entry) => !entry.isDir).map((entry) => entry.name));
    } catch (e) {
      if (generation !== request.current) return;
      setError({ operation: "browse", message: String(e), asked: { target, syncInput } });
      setDirs([]);
      setFiles([]);
    } finally {
      if (generation === request.current) setLoading(false);
    }
  };

  useEffect(() => {
    setPath("");
    setInput("");
    setHistory([]);
    void browse(undefined, true);
    return () => { ++request.current; clearTimeout(pendingInput.current); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hostId]);

  const changeInput = (value: string) => {
    setInput(value);
    clearTimeout(pendingInput.current);
    const { directory } = remoteDirectoryQuery(value, path);
    // A fragment only filters the current snapshot. During a failed or pending
    // navigation, returning to this directory must establish a fresh snapshot.
    if (directory === path && !loading && !error) return;
    const generation = ++request.current;
    setLoading(true);
    setError(null);
    pendingInput.current = setTimeout(() => void browse(directory || undefined, false, generation), 250);
  };

  // 이력을 쌓으며 이동 (클릭/버튼). 입력칸도 해당 경로로 동기화.
  const navigate = (target: string) => {
    setHistory((h) => (path ? [...h, path] : h));
    browse(target, true);
  };
  const goBack = () => {
    const target = history[history.length - 1];
    if (!target) return;
    setHistory((h) => h.slice(0, -1));
    void browse(target, true);
  };

  const select = async () => {
    if (!path || loading || error?.operation === "browse") return;
    setBusy(true);
    setError(null);
    try {
      if (onChoosePath) onChoosePath(path, isRepo);
      else {
        const result = await addServerProject(hostId, path);
        if (result.untrusted) return setAdded({ project: result.project, untrusted: result.untrusted });
        onResolved?.(result.project);
      }
      onClose();
    } catch (e) {
      setError({ operation: "open", message: String(e) });
    } finally {
      setBusy(false);
    }
  };

  const asked = error?.asked;
  const parent = remoteDirectoryParent(path);
  const fl = frag.toLowerCase();
  const shownDirs = dirs.filter((d) => d.toLowerCase().startsWith(fl));
  const shownFiles = files.filter((f) => f.toLowerCase().startsWith(fl));

  // 키보드 탐색 대상: (필터 없을 때) ".." + 폴더들. 파일은 진입 대상 아님.
  const navItems: { label: string; target: string }[] = loading ? [] : [
    ...(!frag && path && parent !== path && error?.operation !== "browse" ? [{ label: "..", target: parent }] : []),
    ...shownDirs.map((d) => ({ label: d, target: `${remoteDirectoryInput(path)}${d}` })),
  ];
  const [hi, setHi] = useState(-1);
  const listRef = useRef<HTMLDivElement>(null);
  // 목록이 바뀌면 하이라이트 초기화
  useEffect(() => setHi(-1), [path, frag]);
  // 하이라이트가 보이도록 스크롤
  useEffect(() => {
    if (hi < 0) return;
    listRef.current?.querySelector<HTMLElement>(`[data-nav="${hi}"]`)?.scrollIntoView({ block: "nearest" });
  }, [hi]);

  const onInputKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setHi((h) => Math.min(navItems.length - 1, h + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setHi((h) => Math.max(-1, h - 1));
    } else if (e.key === "Enter" && hi >= 0 && navItems[hi]) {
      e.preventDefault();
      navigate(navItems[hi].target);
    }
  };

  if (added) {
    const goOn = (close: () => void) => () => {
      onResolved?.(added.project);
      close();
    };
    return (
      <UntrustedProjectDialog
        server={host?.name ?? hostId}
        folder={added.project.path}
        untrusted={added.untrusted}
        onDone={goOn(onClose)}
        onLeave={goOn(onLeave ?? onClose)}
      />
    );
  }

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent
        dismiss="none"
        className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("ssh.projectBrowser.title")} — {host?.name}</DialogTitle>
          <DialogDescription>
            {t("ssh.projectBrowser.hint")}
          </DialogDescription>
        </DialogHeader>
        <div className="grid min-w-0 grid-cols-1 gap-2 py-1">
          <div className="flex gap-1.5">
            <Button
              variant="secondary"
              size="icon-sm"
              title={t("ssh.projectBrowser.back")}
              disabled={history.length === 0}
              onClick={goBack}
            >
              <ArrowLeft className="size-4" />
            </Button>
            <Button
              variant="secondary"
              size="icon-sm"
              title={t("ssh.projectBrowser.parentFolder")}
              disabled={parent === path || !path}
              onClick={() => navigate(parent)}
            >
              <ChevronUp className="size-4" />
            </Button>
            <Input
              autoFocus
              value={input}
              onChange={(e) => changeInput(e.target.value)}
              onKeyDown={onInputKeyDown}
              className="font-mono text-xs"
              placeholder={t("ssh.projectBrowser.pathPlaceholder")}
            />
          </div>
          <div ref={listRef} className="h-64 overflow-y-auto rounded-md border">
            {loading ? (
              <p className="p-3 text-xs text-muted-foreground">{t("common.loading")}</p>
            ) : (
              <div className="p-1">
                {navItems.map((it, i) => (
                  <button type="button"
                    key={`n/${it.label}`}
                    data-nav={i}
                    className={cn(
                      "flex w-full items-center gap-2 rounded px-2 py-1 text-left text-xs hover:bg-accent",
                      hi === i && "bg-accent",
                    )}
                    onMouseEnter={() => setHi(i)}
                    onClick={() => navigate(it.target)}
                  >
                    {it.label === ".." ? (
                      <ChevronUp className="size-3.5 text-muted-foreground" />
                    ) : (
                      <Folder className="size-3.5 shrink-0 text-status-done/80" />
                    )}
                    <span className="truncate">{it.label}</span>
                  </button>
                ))}
                {shownFiles.map((f) => (
                  <div
                    key={`f/${f}`}
                    className="flex w-full items-center gap-2 rounded px-2 py-1 text-left text-xs text-muted-foreground/70"
                  >
                    <FileText className="size-3.5 shrink-0" />
                    <span className="truncate">{f}</span>
                  </div>
                ))}
                {error?.operation !== "browse" && shownDirs.length === 0 && shownFiles.length === 0 && (
                  <p className="px-2 py-1 text-xs text-muted-foreground">
                    {frag ? t("common.noMatches") : t("ssh.projectBrowser.empty")}
                  </p>
                )}
              </div>
            )}
          </div>
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <span className="truncate font-mono">{path}</span>
            {isRepo && (
              <Badge variant="outline" className="h-4 shrink-0 px-1 text-[9px]">
                git
              </Badge>
            )}
          </div>
          {error && (
            <SshFailure
              error={error.message}
              hostId={hostId}
              onRetry={asked && (() => void browse(asked.target, asked.syncInput))}
              leaveDialog={onLeave}
              className="max-w-none"
            >
              <ErrorText className="break-all">{error.message}</ErrorText>
            </SshFailure>
          )}
        </div>
        <DialogActionFooter
          cancelLabel={t("common.cancel")}
          onCancel={onClose}
          confirmLabel={t("ssh.projectBrowser.openFolder")}
          busyLabel={t("common.opening")}
          busy={busy}
          disabled={loading || !path || error?.operation === "browse"}
          onConfirm={select}
        />
      </DialogContent>
    </Dialog>
  );
}
