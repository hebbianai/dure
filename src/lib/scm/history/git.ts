import {
  gitExecLocal,
  sshExecOnce,
  hostToOpts,
  type ExecResult,
  type SshExecBudget,
} from "@/lib/ipc";
import { useStore } from "@/store";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import type { Project } from "@/types";
import { shellQuote } from "@/lib/platform/shell";
import {
  parseProductGitBranches,
  productGitCommitGraph,
  productGitDecoration,
  productGitLogReadLimit,
  productGitLogRevisionArgs,
  type ProductGitBranches,
} from "@/lib/scm/history/gitRefs";

/** Git was never asked: the connection to the project's SSH Host failed
 *  before git could run, because the computer is offline, the server is down
 *  or the Host refused it. `reason` is the backend's own words. */
export class GitHostUnreachable extends Error {
  constructor(
    readonly host: string,
    readonly reason: string,
  ) {
    super(reason);
    this.name = "GitHostUnreachable";
  }
}

/** The connection to the project's SSH Host dropped after git had started, so
 *  git's answer did not come back whole. `reason` is the backend's own words. */
export class GitHostDisconnected extends Error {
  constructor(
    readonly host: string,
    readonly reason: string,
  ) {
    super(reason);
    this.name = "GitHostDisconnected";
  }
}

/** How the backend words an ssh_exec_once request that reached the Host, or
 *  never needed it: refused here as too large, or its answer didn't come back
 *  whole (ssh_exec_timeout, ssh_exec_output_limit). Git may have run, so these
 *  stay the request's own failure. Any other rejection is the connection. */
const EXEC_REFUSAL = /\bssh_exec_[a-z_]+/;
const CONNECTION_LOST = /^ssh_exec_connection_lost:\s*/;

/** Runs a command on the SSH Host with this id, within the named budget or
 *  the route's own. It resolves with the command's result, its own failures
 *  included, rejects with GitHostUnreachable when the connection fails before
 *  the command runs, and rejects with GitHostDisconnected when the connection
 *  drops after the command has started. */
async function sshHostExec(
  hostId: string | undefined,
  command: string,
  budget?: SshExecBudget,
): Promise<ExecResult> {
  const host = useStore.getState().sshHosts.find((h) => h.id === hostId);
  if (!host) return { stdout: "", stderr: t("common.sshHostNotFound"), code: -1 };
  const opts = hostToOpts(host);
  const exec = budget === undefined ? sshExecOnce(opts, command) : sshExecOnce(opts, command, budget);
  return exec.catch((error: unknown) => {
    const reason = errorMessage(error);
    if (CONNECTION_LOST.test(reason)) {
      throw new GitHostDisconnected(host.name, reason.replace(CONNECTION_LOST, "") || reason);
    }
    throw EXEC_REFUSAL.test(reason) ? error : new GitHostUnreachable(host.name, reason);
  });
}

/** What a read on the SSH Host printed. A command that exits with anything
 *  but 0 rejects with its own words (stderr, else stdout); the rest is
 *  sshHostExec's. */
export async function sshHostRead(
  hostId: string | undefined,
  command: string,
  budget?: SshExecBudget,
): Promise<string> {
  const result = await sshHostExec(hostId, command, budget);
  if (result.code !== 0) {
    throw new Error(
      (result.stderr || result.stdout).trim() || `The command exited with status ${result.code}`,
    );
  }
  return result.stdout;
}

/** Runs a git subcommand in the project's repository: locally through
 *  git_exec, on an SSH Host through ssh (see sshHostExec). */
export async function gitExec(project: Project, args: string[]): Promise<ExecResult> {
  if (project.kind === "ssh") {
    const cmd = `git -C ${shellQuote(project.path)} ${args.map(shellQuote).join(" ")}`;
    return sshHostExec(project.sshHostId, cmd);
  }
  return gitExecLocal(project.path, args);
}

export interface GitInfo {
  branch: string;
  ahead: number;
  behind: number;
  /** "M path", "?? path" 같은 짧은 상태 라인들 */
  files: { xy: string; path: string }[];
}

/** Git could not read the checkout: its folder was moved or deleted, is no
 *  longer a repository, or git refuses it. `unreadable` is what git said. */
export interface UnreadableCheckout {
  unreadable: ExecResult;
}

/** 브랜치/ahead·behind + 변경 파일 목록 */
export async function gitInfo(project: Project): Promise<GitInfo | UnreadableCheckout> {
  // Keep both local and SSH observations from refreshing the repository index.
  const r = await gitExec(project, ["--no-optional-locks", "status", "--porcelain=v2", "--branch", "-z"]);
  if (r.code !== 0) return { unreadable: r };
  const info: GitInfo = { branch: "", ahead: 0, behind: 0, files: [] };
  const records = r.stdout.split("\0").values();
  for (const line of records) {
    if (line.startsWith("# branch.head ")) info.branch = line.slice(14).trim();
    else if (line.startsWith("# branch.ab ")) {
      for (const p of line.slice(12).split(/\s+/)) {
        if (p.startsWith("+")) info.ahead = parseInt(p.slice(1), 10) || 0;
        else if (p.startsWith("-")) info.behind = parseInt(p.slice(1), 10) || 0;
      }
    } else if (line.startsWith("1 ")) {
      const parts = line.split(" ");
      info.files.push({ xy: parts[1], path: parts.slice(8).join(" ") });
    } else if (line.startsWith("2 ")) {
      const parts = line.split(" ");
      info.files.push({ xy: parts[1], path: parts.slice(9).join(" ") });
      records.next(); // With -z the original path follows the rename or copy.
    } else if (line.startsWith("? ")) {
      info.files.push({ xy: "??", path: line.slice(2) });
    } else if (line.startsWith("u ")) {
      const parts = line.split(" ");
      info.files.push({ xy: parts[1], path: parts.slice(10).join(" ") });
    }
  }
  return info;
}

/** origin 리모트를 https 웹 URL로 변환 (없으면 null) */
export async function gitRemoteUrl(project: Project): Promise<string | null> {
  const r = await gitExec(project, ["remote", "get-url", "origin"]);
  if (r.code !== 0) return null;
  const raw = r.stdout.trim();
  let m = raw.match(/^git@([^:]+):(.+?)(?:\.git)?$/);
  if (m) return `https://${m[1]}/${m[2]}`;
  m = raw.match(/^(https?:\/\/.+?)(?:\.git)?$/);
  if (m) return m[1];
  return null;
}


export interface GitCommit {
  hash: string;
  shortHash: string;
  subject: string;
  author: string;
  /** ref 이름들 (HEAD, origin/main 등) — 커밋 팁에만 존재 */
  refs: string[];
  /** 부모 커밋 해시들 (머지 커밋은 2개 이상) — 멀티레인 그래프용 */
  parents: string[];
}

const LOG_SEP = "\x1f"; // Unit Separator — 커밋 메시지에 안 나타남

/** 최근 커밋 로그 (그래프용). 위상순(--topo-order), 모든 브랜치 포함. */
export async function gitLog(project: Project, limit = 200): Promise<GitCommit[]> {
  const r = await gitExec(project, [
    "log",
    `--pretty=%H${LOG_SEP}%h${LOG_SEP}%an${LOG_SEP}%D${LOG_SEP}%P${LOG_SEP}%s`,
    "--decorate=full",
    ...productGitLogRevisionArgs(),
    "--topo-order",
    `-n${productGitLogReadLimit(limit)}`,
  ]);
  if (r.code !== 0) return [];
  const out: GitCommit[] = [];
  for (const line of r.stdout.split("\n")) {
    if (!line.trim()) continue;
    const [hash, shortHash, author, refsRaw, parentsRaw, subject] = line.split(LOG_SEP);
    if (!hash) continue;
    const refs = (refsRaw ?? "")
      .split(",")
      .map(productGitDecoration)
      .filter((name): name is string => Boolean(name));
    const parents = (parentsRaw ?? "").split(" ").map((x) => x.trim()).filter(Boolean);
    out.push({ hash, shortHash, author: author ?? "", subject: subject ?? "", refs, parents });
  }
  return productGitCommitGraph(out, limit);
}


export type GitBranches = ProductGitBranches;

/** 로컬/원격 브랜치 목록 + 현재 브랜치 */
export async function gitBranches(project: Project): Promise<GitBranches> {
  const r = await gitExec(project, [
    "branch",
    "-a",
    "--format=%(HEAD)%(refname)",
  ]);
  if (r.code !== 0) return { current: "", local: [], remote: [] };
  return parseProductGitBranches(r.stdout);
}
