import { useUpdateNoticeSnapshot } from "@/lib/updates/useUpdateNoticeSnapshot";
import { useStore } from "@/store";
import { useCallback, useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { GeminiExtensionSettings } from "@/components/agents/GeminiExtension";
import { GEMINI_PROVIDER, refreshGeminiExtensions, useGeminiExtensions, useGeminiInstallation } from "@/lib/agents/geminiExtension";
import { ProviderInstallList } from "@/components/agents/ProviderInstallCommandRow";
import { Disclosure } from "@/components/ui/disclosure";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Titled } from "@/components/ui/tooltip";
import { CodeBlock } from "@/components/common/CodeBlock";
import { ProviderCliQuarantineNotice } from "@/components/settings/ProviderCliQuarantineNotice";
import { ProviderCliUpdateRow } from "@/components/settings/ProviderCliUpdateRow";
import { SettingRow } from "@/components/settings/SettingsSection";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { StatusDot } from "@/components/ui/status-dot";
import {
  providerPreflight,
  providerWiringFile,
  providerWiringStatus,
  type ProviderPreflight,
  type ProviderWiringFile,
  type ProviderWiringFileKind,
  type ProviderWiringStatus,
} from "@/lib/ipc";
import { activeAccount } from "@/lib/agents/providers";
import {
  refreshInstalledProviders,
  useVisibleProviders,
} from "@/lib/agents/agentInstalls";
import {
  missingProviderInstallCommands,
  type ProviderInstallCommand,
  offeredProviderInstallCommand,
} from "@/lib/agents/providerInstallCommand";
import { providerInstallBeside } from "@/lib/agents/providerInstallPane";
import { providerExecutable } from "@/lib/agents/providerPreflight";
import {
  completionSource,
  hasCompletionSource,
  providerWiringRows,
  type CodexWiringRow,
} from "@/lib/settings/providerWiring";
import {
  preflightDisplay,
  type PreflightDisplay,
} from "@/lib/agents/providerPreflightStatus";
import {
  providerCapabilities,
  type ProviderCapabilityKey,
} from "@/lib/settings/providerCapabilities";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";
import { cn } from "@/lib/utils";

const PREFLIGHT_CONCURRENCY = 3;

const OK_TONE = "text-muted-foreground";
const WARN_TONE = "text-status-warn";

/** 3상 상태 텍스트 — 충족/미충족은 각 행이 자기 낱말을 쓰고(§6 레이블이 곧
 *  벌어지는 일), 해당 없음(null)만 공통 문구다. */
function stateText(
  value: boolean | null,
  labels: { on: string; off: string },
): { label: string; tone: string } {
  if (value === null) return { label: t("settings.providers.wiring.notApplicable"), tone: OK_TONE };
  return value
    ? { label: labels.on, tone: OK_TONE }
    : { label: labels.off, tone: WARN_TONE };
}

type ChipTone = "ok" | "warn" | "muted";

/** A status as a dot and a word: the tone lives in the dot, the word stays
 *  quiet, so a row's right edge is the same small thing on every row. */
function StatusChip({ label, tone }: { label: string; tone: ChipTone }) {
  return (
    <span className="inline-flex shrink-0 items-center gap-1.5 text-meta font-medium text-muted-foreground">
      <StatusDot tone={tone === "ok" ? "done" : tone === "warn" ? "warn" : "muted"} />
      {label}
    </span>
  );
}

const CODEX_ROW_COPY: Record<
  CodexWiringRow["key"],
  () => { title: string; desc: string; on: string; off: string }
> = {
  notifyPublished: () => ({
    title: t("settings.providers.wiring.reportScriptTitle"),
    desc: t("settings.providers.wiring.reportScriptDesc"),
    on: t("settings.providers.wiring.deployed"),
    off: t("settings.providers.wiring.notDeployed"),
  }),
  notifyMerged: () => ({
    title: t("settings.providers.wiring.overlayTitle"),
    desc: t("settings.providers.wiring.overlayDesc"),
    on: t("common.connected"),
    off: t("settings.providers.wiring.notWired"),
  }),
  trustRekeyed: () => ({
    title: t("settings.providers.wiring.hookTrustTitle"),
    desc: t("settings.providers.wiring.hookTrustDesc"),
    on: t("settings.providers.wiring.hookTrustOn"),
    off: t("settings.providers.wiring.hookTrustOff"),
  }),
};

/** provider별 raw 파일 목록 — 배선 행이 실제로 가리키는 파일들. 토큰 파일은
 *  백엔드 enum에서 제외돼 있다. */
const RAW_FILES: Partial<
  Record<Provider, { kind: ProviderWiringFileKind; label: () => string }[]>
> = {
  claude: [
    { kind: "claudeManagedSettings", label: () => "managed-claude-settings.json" },
  ],
  codex: [
    { kind: "codexNotifyScript", label: () => "managed-codex-notify.sh" },
    { kind: "codexOverlayConfig", label: () => t("settings.providers.rawFiles.codexOverlayConfig") },
    { kind: "codexCanonicalConfig", label: () => "~/.codex/config.toml" },
    { kind: "codexCanonicalHooks", label: () => "~/.codex/hooks.json" },
  ],
};

const CAPABILITY_LABEL: Record<ProviderCapabilityKey, () => string> = {
  resume: () => t("settings.providers.capability.resume"),
  resumeById: () => t("settings.providers.capability.resumeById"),
  conversationList: () => t("settings.providers.capability.conversationList"),
  fork: () => t("settings.providers.capability.fork"),
  accountIsolation: () => t("settings.providers.capability.accountIsolation"),
  login: () => t("common.login"),
  accountPage: () => t("settings.providers.capability.accountPage"),
  skipPermissions: () => t("settings.providers.capability.skipPermissions"),
  workflowDelegate: () => t("common.delegateTask"),
  model: () => t("settings.providers.capability.model"),
  headless: () => t("settings.providers.capability.headless"),
  mcp: () => t("settings.providers.capability.mcp"),
  configFile: () => t("settings.providers.capability.configFile"),
  configDirEnv: () => t("settings.providers.capability.configDirEnv"),
};

/** The four things a CLI is asked to do, so fourteen commands read as four
 *  short lists with the command on one axis instead of fourteen pills each
 *  carrying its own. Order inside a group follows providerCapabilities. */
const CAPABILITY_GROUPS: ReadonlyArray<{
  key: string;
  label: () => string;
  keys: readonly ProviderCapabilityKey[];
}> = [
  {
    key: "conversations",
    label: () => t("settings.providers.capability.group.conversations"),
    keys: ["resume", "resumeById", "conversationList", "fork"],
  },
  {
    key: "account",
    label: () => t("settings.providers.capability.group.account"),
    keys: ["accountIsolation", "login", "accountPage", "configDirEnv"],
  },
  {
    key: "run",
    label: () => t("settings.providers.capability.group.run"),
    keys: ["workflowDelegate", "model", "headless", "skipPermissions"],
  },
  {
    key: "setup",
    label: () => t("settings.providers.capability.group.setup"),
    keys: ["mcp", "configFile"],
  },
];

function CapabilityList({ provider }: { provider: Provider }) {
  const rows = providerCapabilities(provider).map((row) =>
    row.key === "skipPermissions" && row.supported
      ? { ...row, detail: t("agents.chat.permissionSkip") }
      : row,
  );
  const supported = rows.filter((row) => row.supported);
  const missing = rows.length - supported.length;
  // The count says what it counts: all of them, or how many are not there —
  // and the ones that are not stay in their group, dimmed, so the reader
  // sees which (owner call 2026-09-14). "14/14" said neither.
  const count =
    missing === 0
      ? t("settings.providers.capability.allAvailable", { count: rows.length })
      : t("settings.providers.capability.someAvailable", {
          supported: supported.length,
          total: rows.length,
          missing,
        });
  return (
    <div className="@container flex w-full flex-col gap-3">
      <SettingRow title={t("settings.providers.capability.sectionTitle")} align="center">
        <span className={cn("text-xs", supported.length === 0 ? WARN_TONE : OK_TONE)}>{count}</span>
      </SettingRow>
      {supported.length === 0 ? (
        <p className="w-full text-xs text-muted-foreground">
          {t("settings.providers.capability.noneConfirmed")}
        </p>
      ) : (
        <div className="grid grid-cols-1 gap-x-6 gap-y-2 @md:grid-cols-2">
          {CAPABILITY_GROUPS.map((group) => {
            const items = rows.filter((row) => group.keys.includes(row.key));
            if (items.length === 0) return null;
            return (
              <div key={group.key} className="flex flex-col">
                <span className="pb-0.5 text-[11px] leading-[18px] font-medium text-muted-foreground">
                  {group.label()}
                </span>
                {items.map((row) => (
                  <div
                    key={row.key}
                    className={cn(
                      "flex items-baseline justify-between gap-3 py-1 text-xs",
                      !row.supported && "text-muted-foreground/60",
                    )}
                  >
                    <span className="shrink-0">{CAPABILITY_LABEL[row.key]()}</span>
                    <Titled title={row.detail}>
                      <span
                        className={cn(
                          "min-w-0 truncate text-right font-mono text-meta",
                          row.supported ? "text-muted-foreground" : "text-muted-foreground/40",
                        )}
                      >
                        {row.supported ? row.detail : "—"}
                      </span>
                    </Titled>
                  </div>
                ))}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

interface OpenRawFile {
  provider: Provider;
  kind: ProviderWiringFileKind;
  file: ProviderWiringFile | null;
  error: string | null;
}

type ProbeState = "loading" | "failed" | "ready";

function probeStateText(state: ProbeState): { label: string; tone: string } {
  return state === "failed"
    ? { label: t("common.unverified"), tone: WARN_TONE }
    : { label: t("common.checking"), tone: OK_TONE };
}

function completionCopy(
  provider: Provider,
  wiring: ProviderWiringStatus | null,
  state: ProbeState,
  providerVersion: string | undefined,
): { label: string; tone: string } {
  if (!hasCompletionSource(provider)) {
    return { label: t("settings.providers.wiring.notApplicable"), tone: OK_TONE };
  }
  if (state !== "ready") return probeStateText(state);
  const source = completionSource(provider, wiring, providerVersion);
  if (source === "hook_events") {
    return { label: t("settings.providers.notifySource.hookEvents"), tone: OK_TONE };
  }
  if (source === "turn_notify") {
    return { label: t("settings.providers.notifySource.turnReport"), tone: OK_TONE };
  }
  return { label: t("settings.providers.notifySource.screenInference"), tone: WARN_TONE };
}

/** The page's older text-tone statuses (a colour class) as a chip tone. */
function chipTone(status: { label: string; tone: string }): {
  label: string;
  tone: ChipTone;
} {
  return { label: status.label, tone: status.tone === WARN_TONE ? "warn" : "ok" };
}

function cliStatus(display: PreflightDisplay): { label: string; tone: string } {
  return {
    label: display.label,
    tone: display.tone === "ok" ? OK_TONE : WARN_TONE,
  };
}

/** Why a CLI is not ready: the app's sentence leads, and the preflight's own
 *  words sit beneath it, muted and selectable, as a Chat failure's cause does.
 *  Both may carry a path, so they wrap rather than run out. */
function CliNotReadyDetail({ detail, message }: { detail: string; message?: string }) {
  return (
    <>
      <span className="[overflow-wrap:anywhere]">{detail}</span>
      {message && (
        <span
          data-selectable
          className="mt-0.5 block text-muted-foreground/80 [overflow-wrap:anywhere]"
        >
          {message}
        </span>
      )}
    </>
  );
}

/** One bounded probe for the list. Rechecking an updated CLI only touches its row. */
export function useProviderDetails(providers: readonly Provider[], enabled: boolean, profileId?: string) {
  const [wiring, setWiring] = useState<ProviderWiringStatus | null>(null);
  const [wiringFailed, setWiringFailed] = useState(false);
  const [preflights, setPreflights] = useState<
    Partial<Record<Provider, ProviderPreflight | null>>
  >({});
  const [rawFile, setRawFile] = useState<OpenRawFile | null>(null);
  const installed = useStore((state) => state.installedAgents);
  const visibleProviders = useVisibleProviders();
  const geminiProfile = visibleProviders.includes(GEMINI_PROVIDER) ? profileId : undefined;
  const gemini = useGeminiExtensions(geminiProfile);
  const installation = useGeminiInstallation(gemini);
  const terminal = useSignInDialog();
  const install = (entry: ProviderInstallCommand) =>
    void terminal.open({
      ...providerInstallBeside(entry),
      finishesAlone: true,
      onExit: () => {
        void refreshInstalledProviders();
        void refreshPreflight(entry.provider);
      },
    });

  const wiringState: ProbeState = wiringFailed
    ? "failed"
    : wiring === null
      ? "loading"
      : "ready";

  const toggleRawFile = (provider: Provider, kind: ProviderWiringFileKind) => {
    if (rawFile?.provider === provider && rawFile.kind === kind) {
      setRawFile(null);
      return;
    }
    setRawFile({ provider, kind, file: null, error: null });
    providerWiringFile(kind, activeAccount("codex")?.dir)
      .then((file) =>
        setRawFile((current) =>
          current?.provider === provider && current.kind === kind
            ? { ...current, file }
            : current,
        ),
      )
      .catch((error: unknown) =>
        setRawFile((current) =>
          current?.provider === provider && current.kind === kind
            ? { ...current, error: String(error) }
            : current,
        ),
      );
  };

  // Opening Details or updating a CLI checks only that provider.
  const refreshPreflight = useCallback(async (provider: Provider) => {
    try {
      const preflight = await providerPreflight({
        provider,
        command: providerExecutable(provider),
        cwd: "/",
      });
      setPreflights((current) => ({ ...current, [provider]: preflight }));
    } catch {
      setPreflights((current) => ({ ...current, [provider]: null }));
    }
  }, []);

  const updates = useUpdateNoticeSnapshot().notices.flatMap(notice => notice.providerUpdates ?? []);
  const [scan, setScan] = useState<ProbeState>("loading");
  const [expanded, setExpanded] = useState<Provider>();
  function scanInstalled() {
    setScan("loading");
    setWiring(null);
    setWiringFailed(false);
    void refreshInstalledProviders().then(ok => setScan(ok ? "ready" : "failed"));
    void providerWiringStatus(activeAccount("codex")?.dir).then(setWiring, () => setWiringFailed(true));
  }
  useEffect(() => {
    if (enabled) scanInstalled();
  }, [enabled]);

  // Only an explicit recheck runs every CLI. Bound simultaneous processes.
  function recheck() {
    if (geminiProfile) refreshGeminiExtensions(geminiProfile);
    scanInstalled();
    setPreflights({});
    const queue = [...providers];
    async function run() {
      for (let next = queue.shift(); next; next = queue.shift()) await refreshPreflight(next);
    }
    for (let i = 0; i < PREFLIGHT_CONCURRENCY; i++) void run();
  }

  const status = (provider: Provider) => preflightDisplay(preflights[provider]);
  function attention(provider: Provider) {
    const messages = [];
    if (updates.includes(provider)) messages.push(t("settings.agentTooling.status.updateAvailable"));
    const result = preflights[provider];
    if (status(provider).key === "unusable" || result?.status === "version_timeout" || result?.status === "version_failed")
      messages.push(t("settings.providers.cli.unusable"));
    if (wiring && providerWiringRows(provider, wiring).some(row => row.key === "trustRekeyed" && row.value === false))
      messages.push(t("settings.agents.hookTrust"));
    return messages;
  }
  function details(provider: Provider) {
    const spec = PROVIDERS[provider];
    const preflight = preflights[provider];
    const display = preflightDisplay(preflight);
    const completion = completionCopy(provider, wiring, wiringState, preflight?.version);
    const versionLabel = preflight?.version?.replace(
      /\s*\(([^)]*)\)\s*$/,
      (match, inner: string) => (inner.trim() === spec.label ? "" : match),
    );
    const rawFiles = RAW_FILES[provider];
    const installCommand =
      display.key === "missing" ? offeredProviderInstallCommand(provider) : undefined;
    return (
      <Disclosure label={t("common.details")} data-provider-details={provider} open={expanded === provider}
        onOpenChange={open => {
          if (open && preflight === undefined) void refreshPreflight(provider);
          setExpanded(current => open ? provider : current === provider ? undefined : current);
        }}
        bodyClassName="mt-3 flex flex-col gap-4">
        {expanded === provider && <>
          <SettingRow
            title="CLI"
            desc={
              preflight?.ready ? (
                <span className="font-mono break-all">
                  {preflight.resolvedPath ?? preflight.commandPath ?? spec.cmd}
                </span>
              ) : display.detail ? (
                <CliNotReadyDetail detail={display.detail} message={display.message} />
              ) : undefined
            }
          >
            {versionLabel && <Badge size="sm" variant="secondary" className="mr-2 font-mono">{versionLabel}</Badge>}
            <StatusChip {...chipTone(cliStatus(display))} />
          </SettingRow>
          {installCommand && (
            <ProviderInstallList
              entries={[{ provider, command: installCommand }]}
              onInstall={install}
            />
          )}
          <SettingRow
            title={t("settings.providers.notifySource.title")}
            desc={t("settings.providers.notifySource.desc")}
          >
            <StatusChip {...chipTone(completion)} />
          </SettingRow>
        {preflight?.ready && (
          <ProviderCliUpdateRow
            provider={provider}
            preflight={preflight}
            refreshPreflight={refreshPreflight}
          />
        )}
        {preflight && !preflight.ready && (
          <ProviderCliQuarantineNotice
            provider={provider}
            preflight={preflight}
            refreshPreflight={refreshPreflight}
          />
        )}
        <CapabilityList provider={provider} />
        {providerWiringRows(provider, wiring).map((row) => {
          const copy = CODEX_ROW_COPY[row.key]();
          return (
            <SettingRow key={row.key} title={copy.title} desc={copy.desc}>
              <StatusChip
                {...chipTone(
                  wiringState === "ready"
                    ? stateText(row.value, copy)
                    : probeStateText(wiringState),
                )}
              />
            </SettingRow>
          );
        })}
        {rawFiles && (
          <div className="flex w-full flex-col gap-3">
            <SettingRow
              title={t("settings.providers.rawFiles.title")}
              desc={t("settings.providers.rawFiles.desc")}
            />
            <div className="flex flex-wrap gap-2">
              {rawFiles.map(({ kind, label }) => {
                const open = rawFile?.provider === provider && rawFile.kind === kind;
                return (
                  <Button
                    key={kind}
                    type="button"
                    variant={open ? "outline" : "ghost"}
                    className="h-8 gap-2 rounded-md px-2 text-xs"
                    aria-expanded={open}
                    aria-controls={`raw-file-${provider}-${kind}`}
                    onClick={() => toggleRawFile(provider, kind)}
                  >
                    <DisclosureChevron open={open} className="text-current" />
                    {label()}
                  </Button>
                );
              })}
            </div>
            {rawFile?.provider === provider && (
              <div
                id={`raw-file-${provider}-${rawFile.kind}`}
                className="flex flex-col gap-1.5"
              >
                {rawFile.file && (
                  <span className="font-mono text-[11px] break-all text-muted-foreground">
                    {rawFile.file.path}
                    {rawFile.file.truncated && ` — ${t("settings.providers.rawFiles.truncated")}`}
                  </span>
                )}
                {rawFile.error ? (
                  <span className="text-xs text-muted-foreground">{rawFile.error}</span>
                ) : rawFile.file ? (
                  <CodeBlock
                    maxHeightClass="max-h-72"
                    className="border-0 bg-foreground/5 leading-relaxed break-all text-foreground"
                  >
                    {rawFile.file.content}
                  </CodeBlock>
                ) : (
                  <span className="text-xs text-muted-foreground">{t("common.checking")}</span>
                )}
              </div>
            )}
          </div>
        )}
        </>}
      </Disclosure>
    );
  }
  const others = missingProviderInstallCommands(visibleProviders, [...providers]);
  return {
    installed, status, scan, attention, details, dialog: terminal.dialog,
    geminiMissing: !!gemini?.homes.length,
    geminiInstalled: installation.installed,
    geminiExtension: gemini && <GeminiExtensionSettings snapshot={gemini} open={terminal.open} {...installation} />,
    installers: others.length > 0 && <ProviderInstallList entries={others} onInstall={install} />,
    recheck: <Button type="button" variant="ghost" size="icon-sm" onClick={recheck}
      aria-label={t("common.recheck")} title={t("common.recheck")}><RefreshCw /></Button>,
  };
}
