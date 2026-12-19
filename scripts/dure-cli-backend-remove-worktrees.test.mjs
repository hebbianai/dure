import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { parseWorktrees, worktreesScript } from "../cli/lib/backend-remove-worktrees.mjs";

const scratch = [];
afterEach(() => {
  for (const path of scratch.splice(0)) rmSync(path, { recursive: true, force: true });
});

const ENVIRONMENT = { PATH: process.env.PATH, GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_NAME: "QA", GIT_AUTHOR_EMAIL: "qa@example.invalid",
  GIT_COMMITTER_NAME: "QA", GIT_COMMITTER_EMAIL: "qa@example.invalid" };

function server() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "dure-remove-worktrees-")));
  scratch.push(root);
  const home = join(root, "home");
  mkdirSync(home);
  const environment = { ...ENVIRONMENT, HOME: home };
  const git = (folder, ...args) => {
    // No maintenance of Git's own that still runs when the look begins.
    const quiet = ["-c", "maintenance.auto=false", "-c", "gc.auto=0"];
    const run = spawnSync("git", ["-C", folder, ...quiet, ...args], { env: environment, encoding: "utf8" });
    if (run.status !== 0) throw new Error(run.stderr);
    return run.stdout;
  };
  const repository = (name) => {
    const folder = join(root, name);
    mkdirSync(folder, { recursive: true });
    git(folder, "init", "-q");
    writeFileSync(join(folder, "file.txt"), "one\n");
    git(folder, "add", ".");
    git(folder, "commit", "-q", "-m", "one");
    return folder;
  };
  const worktree = (folder, name) => {
    const path = join(root, name);
    git(folder, "worktree", "add", "-q", "--detach", path);
    return path;
  };
  const look = (folders, { shell = "sh", seconds, env = {} } = {}) => {
    const run = spawnSync(shell, ["-s"], {
      input: worktreesScript(folders, seconds), env: { ...environment, ...env }, encoding: "utf8",
    });
    expect(run.status, run.stderr).toBe(0);
    return parseWorktrees(Buffer.from(run.stdout));
  };
  return { root, git, repository, worktree, look };
}

/** Every file under `root` with its content and when it changed. */
const contents = (root) =>
  readdirSync(root, { recursive: true }).map(String).sort().map((name) => {
    const stat = statSync(join(root, name), { throwIfNoEntry: false });
    return [name, stat?.mtimeMs, stat?.isFile() ? readFileSync(join(root, name), "latin1") : null];
  });

describe.skipIf(process.platform === "win32")("the worktrees with uncommitted work on a server", () => {
  it.each(["sh", "bash", "dash"].filter((shell) => spawnSync(shell, ["-c", ":"]).status === 0))(
    "finds them in every repository a session worked in, with %s, and changes nothing",
    (shell) => {
      const { root, repository, worktree, look } = server();
      const shop = repository("shop");
      const clean = worktree(shop, "clean");
      const changed = worktree(shop, "changed");
      writeFileSync(join(changed, "file.txt"), "two\n");
      const odd = worktree(shop, "it's $(touch owned) \"new\" `x`");
      writeFileSync(join(odd, "new file"), "");
      const api = repository("api");
      writeFileSync(join(api, "left.txt"), "mine");
      mkdirSync(join(shop, "src"));
      mkdirSync(join(root, "notes"));
      const before = contents(root);

      // From one worktree, from a folder inside a repository, twice, from a
      // folder that is in none, and from one that is gone.
      const found = look([clean, join(shop, "src"), shop, api, join(root, "notes"), join(root, "gone")], { shell });

      expect(found.uncommitted.sort()).toEqual([api, changed, odd].sort());
      expect(found.unread).toEqual([]);
      expect(contents(root)).toEqual(before);
      expect(existsSync(join(root, "owned"))).toBe(false);
    },
  );

  it.skipIf(process.getuid?.() === 0)("names a worktree it can't read, and goes on", () => {
    const { repository, worktree, look } = server();
    const shop = repository("shop");
    const closed = worktree(shop, "closed");
    const changed = worktree(shop, "changed");
    writeFileSync(join(changed, "new.txt"), "");
    chmodSync(closed, 0o000);
    try {
      expect(look([shop])).toEqual({ uncommitted: [changed], unread: [closed] });
      expect(look([closed, changed])).toEqual({ uncommitted: [changed], unread: [closed] });
    } finally {
      chmodSync(closed, 0o700);
    }
  });

  it("names a repository git refuses to read, and a broken one", () => {
    const { root, repository, look } = server();
    const broken = repository("broken");
    writeFileSync(join(broken, ".git", "HEAD"), "");
    mkdirSync(join(root, "half"));
    writeFileSync(join(root, "half", ".git"), "gitdir: /nowhere\n");
    expect(look([broken, join(root, "half")])).toEqual({ uncommitted: [], unread: [broken, join(root, "half")] });
  });

  it("says nothing of a worktree whose folder was deleted, or of a bare repository", () => {
    const { root, git, repository, worktree, look } = server();
    const shop = repository("shop");
    rmSync(worktree(shop, "deleted"), { recursive: true });
    git(root, "clone", "-q", "--bare", shop, "store.git");
    const fromBare = join(root, "from-bare");
    git(join(root, "store.git"), "worktree", "add", "-q", "--detach", fromBare);
    writeFileSync(join(fromBare, "new.txt"), "");
    expect(look([shop, fromBare])).toEqual({ uncommitted: [fromBare], unread: [] });
  });

  it.skipIf(process.getuid?.() === 0)("names what it can't look at, and never takes it for gone", () => {
    const { root, git, repository, worktree, look } = server();
    const shop = repository("shop");
    mkdirSync(join(root, "elsewhere"));
    const behind = worktree(shop, "elsewhere/behind");
    writeFileSync(join(behind, "new.txt"), "");
    const deleted = worktree(shop, "deleted");
    rmSync(deleted, { recursive: true });
    chmodSync(join(root, "elsewhere"), 0o000);
    try {
      expect(look([shop])).toEqual({ uncommitted: [], unread: [behind] });
    } finally {
      chmodSync(join(root, "elsewhere"), 0o755);
    }
    // On a disk that isn't there: nothing is left of the way to it.
    expect(look([join(root, "disk", "shop")])).toEqual({ uncommitted: [], unread: [join(root, "disk", "shop")] });
    expect(look([shop])).toEqual({ uncommitted: [behind], unread: [] });
    // A second repository, with a folder of the same name elsewhere.
    const api = repository("api");
    writeFileSync(join(api, "new.txt"), "");
    expect(look([shop, api], { env: { CDPATH: root } }).uncommitted.sort()).toEqual([api, behind].sort());
    // Its Git folder lies elsewhere.
    const apart = join(root, "apart");
    git(root, "init", "-q", `--separate-git-dir=${join(root, "apart.git")}`, apart);
    git(apart, "commit", "-q", "--allow-empty", "-m", "one");
    writeFileSync(join(apart, "new.txt"), "");
    expect(look([apart])).toEqual({ uncommitted: [apart], unread: [] });
  });

  it.skipIf(process.getuid?.() === 0)("looks into each submodule by its own settings, and runs no program they name", () => {
    const { root, git, repository, look } = server();
    const library = repository("library");
    const inner = repository("inner");
    const shop = repository("shop");
    const add = (folder, from, name) => {
      git(folder, "-c", "protocol.file.allow=always", "submodule", "add", "-q", from, name);
      git(folder, "config", "-f", ".gitmodules", `submodule.${name}.ignore`, "all");
      git(folder, "add", ".");
      git(folder, "commit", "-q", "-m", `add ${name}`);
    };
    add(library, inner, "inner one");
    add(shop, library, "library");
    git(shop, "-c", "protocol.file.allow=always", "submodule", "update", "-q", "--init", "--recursive");
    git(shop, "config", "diff.ignoreSubmodules", "all");
    const [submodule, nested] = [join(shop, "library"), join(shop, "library", "inner one")];
    // A filter that only the submodule's own settings name.
    writeFileSync(join(submodule, ".gitattributes"), "*.txt filter=mine\n");
    git(submodule, "add", ".gitattributes");
    git(submodule, "commit", "-q", "-m", "attributes");
    git(shop, "add", "--force", "library");
    // Older versions of Git see nothing to commit in a submodule they ignore.
    git(shop, "-c", "submodule.library.ignore=none", "-c", "diff.ignoreSubmodules=none", "commit", "-q", "-m", "library");
    git(submodule, "config", "filter.mine.clean", `sh -c 'echo ran >> "${join(root, "ran")}"; cat'`);
    git(submodule, "config", "filter.mine.required", "true");
    const later = new Date(Date.now() + 60_000);
    utimesSync(join(submodule, "file.txt"), later, later);
    expect(look([shop])).toEqual({ uncommitted: [], unread: [] });
    expect(existsSync(join(root, "ran"))).toBe(false);

    // Each is named by its own folder.
    writeFileSync(join(nested, "file.txt"), "mine\n");
    expect(look([shop])).toEqual({ uncommitted: [nested], unread: [] });
    writeFileSync(join(submodule, "new.txt"), "");
    expect(look([shop]).uncommitted.sort()).toEqual([nested, submodule].sort());
    // A commit there that the repository doesn't have yet is its own change.
    git(nested, "commit", "-q", "-a", "-m", "mine");
    expect(look([shop]).uncommitted).toEqual([submodule]);
    expect(existsSync(join(root, "ran"))).toBe(false);
    chmodSync(nested, 0o000);
    try {
      expect(look([shop]).unread).toContain(nested);
    } finally {
      chmodSync(nested, 0o755);
    }
  });

  it("runs no filter and fetches nothing that a repository's settings name", () => {
    const { root, git, repository, look } = server();
    const shop = repository("shop");
    writeFileSync(join(shop, ".gitattributes"), "*.txt filter=mine\n");
    git(shop, "add", ".");
    git(shop, "commit", "-q", "-m", "two");
    git(shop, "config", "filter.mine.clean", `sh -c 'echo ran >> "${join(root, "ran")}"; cat'`);
    git(shop, "config", "filter.mine.required", "true");
    const later = new Date(Date.now() + 60_000);
    utimesSync(join(shop, "file.txt"), later, later);
    expect(look([shop])).toEqual({ uncommitted: [], unread: [] });
    expect(existsSync(join(root, "ran"))).toBe(false);

    // A clone that left a file's earlier content behind, and where it would get it.
    git(shop, "config", "uploadpack.allowFilter", "true");
    const partial = join(root, "partial");
    git(root, "-c", "protocol.file.allow=always", "clone", "-q", "--no-checkout", "--filter=blob:none", `file://${shop}`, partial);
    git(partial, "config", "remote.origin.uploadpack", `touch '${join(root, "ran")}'; git-upload-pack`);
    const packs = () => readdirSync(join(partial, ".git", "objects", "pack")).length;
    const before = packs();
    look([partial]);
    expect(existsSync(join(root, "ran"))).toBe(false);
    expect(packs()).toBe(before);
  });

  it("stops in the middle of a repository when its time is over, and names the rest", () => {
    const { root, repository, worktree, look } = server();
    const shop = repository("shop");
    const all = [shop, worktree(shop, "one"), worktree(shop, "two")];
    for (const folder of all) writeFileSync(join(folder, "new.txt"), "");
    // A git that takes the whole time for one worktree.
    const bin = join(root, "bin");
    mkdirSync(bin);
    const git = spawnSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).stdout.trim();
    writeFileSync(join(bin, "git"), `#!/bin/sh\ncase " $* " in *" status "*) sleep 2;; esac\nexec '${git}' "$@"\n`, { mode: 0o755 });
    const { uncommitted, unread } = look([shop], { seconds: 2, env: { PATH: `${bin}:${process.env.PATH}` } });
    expect([uncommitted.length, unread.length]).toEqual([1, 2]);
    expect([...uncommitted, ...unread].sort()).toEqual(all.sort());
  });

  it("names every worktree it had no time for", () => {
    const { repository, worktree, look } = server();
    const shop = repository("shop");
    writeFileSync(join(worktree(shop, "changed"), "new.txt"), "");
    const api = repository("api");
    const started = Date.now();
    const { uncommitted, unread } = look([shop, api], { seconds: 0 });
    expect(uncommitted).toEqual([]);
    expect(unread).toEqual([shop, api]);
    expect(Date.now() - started).toBeLessThan(5_000);
  });

  it("runs nothing a repository's settings name, and isn't led elsewhere by the environment", () => {
    const { root, git, repository, look } = server();
    const shop = repository("shop");
    const api = repository("api");
    writeFileSync(join(api, "new.txt"), "");
    const spy = join(root, "spy");
    writeFileSync(spy, `#!/bin/sh\ntouch ${join(root, "ran")}\n`, { mode: 0o755 });
    git(shop, "config", "core.fsmonitor", spy);
    git(shop, "config", "core.hooksPath", root);
    expect(look([shop], { env: { GIT_DIR: join(api, ".git"), GIT_WORK_TREE: api } })).toEqual({ uncommitted: [], unread: [] });
    expect(existsSync(join(root, "ran"))).toBe(false);
  });

  it("doesn't leave out a name with a line break", () => {
    const { root, repository, look } = server();
    const shop = repository("shop");
    expect(look([`${root}/two\nlines`, shop]).unread).toEqual(["a folder with a line break in its name"]);
  });

  it("can't look without git", () => {
    const { repository, look } = server();
    const tools = mkdtempSync(join(tmpdir(), "dure-remove-tools-"));
    scratch.push(tools);
    for (const tool of ["env", "sed", "date"]) {
      const real = spawnSync("sh", ["-c", `command -v ${tool}`], { encoding: "utf8" }).stdout.trim();
      writeFileSync(join(tools, tool), `#!/bin/sh\nexec ${real} "$@"\n`, { mode: 0o755 });
    }
    expect(look([repository("shop")], { shell: "/bin/sh", env: { PATH: tools } })).toBeNull();
  });
});
