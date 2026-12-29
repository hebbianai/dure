#!/usr/bin/env node

// `pnpm ui:capture <fixture> [--before [<ref>]]`: light and dark English
// captures of the app or a QA browser fixture in headless Chromium, with no
// native app. The canned Tauri backend of `pnpm dev:frontend` answers in place
// of the desktop app. `--before` also captures the merge-base with main (or
// <ref>) from a temporary detached checkout, so a pull request can show the
// change before and after. Images go to output/playwright/ui-capture/.

import { spawn, spawnSync } from "node:child_process";
import { existsSync, rmSync } from "node:fs";
import { mkdir, mkdtemp, realpath, writeFile } from "node:fs/promises";
import { constants, tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { chromium } from "@playwright/test";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { createTauriStandInPlugin } from "../lib/vite-tauri-stand-in.mjs";
import { startFixtureViteServer } from "./lib/fixture-vite-server.mjs";
import {
  parseUiCaptureArguments,
  UI_CAPTURE_BASE_BRANCHES,
  UI_CAPTURE_FIXTURES,
  UI_CAPTURE_USAGE,
  uiCaptureFileName,
  uiCaptureFixtureList,
  uiCaptureViews,
} from "./lib/ui-capture-plan.mjs";

const repoRoot = resolve(import.meta.dirname, "../..");
const captureRoot = resolve(repoRoot, "output/playwright/ui-capture");
const LOAD_ATTEMPTS = 6;
// A cold first load bundles the app's dependencies before it answers.
const LOAD_TIMEOUT_MS = 120_000;
const RENDER_TIMEOUT_MS = 30_000;

function git(args, { cwd = repoRoot, allowFailure = false } = {}) {
  const result = spawnSync("git", args, {
    cwd,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
  });
  if (result.status !== 0 && !allowFailure) {
    throw new Error(`git ${args.join(" ")} failed: ${(result.stderr || result.stdout).trim()}`);
  }
  return result.status === 0 ? result.stdout.trim() : null;
}

/** The commit `--before` captures: `ref` as given, else where this branch
 * left main. */
function beforeCommit(ref) {
  if (ref !== null) {
    const commit = git(["rev-parse", "--verify", "--quiet", `${ref}^{commit}`], {
      allowFailure: true,
    });
    if (!commit) throw new Error(`There is no commit named ${ref} to capture before.`);
    return commit;
  }
  const main = UI_CAPTURE_BASE_BRANCHES.find((branch) =>
    git(["rev-parse", "--verify", "--quiet", `${branch}^{commit}`], { allowFailure: true }),
  );
  if (!main) {
    throw new Error(
      `No ${UI_CAPTURE_BASE_BRANCHES.join(", ")} branch to compare with: name the commit, as in --before <ref>.`,
    );
  }
  return git(["merge-base", "HEAD", main]);
}

/** Refuses a page that this checkout, or the commit to capture before, does
 * not have, before anything is installed or started. */
function requirePage(page, base) {
  if (!existsSync(resolve(repoRoot, page))) {
    throw new Error(`${page} is not in this checkout.`);
  }
  if (base !== null && git(["cat-file", "-e", `${base}:${page}`], { allowFailure: true }) === null) {
    throw new Error(
      `${page} is not in ${base.slice(0, 12)}, so it has no before: capture it without --before.`,
    );
  }
}

/** pnpm as this script was started with it, or the version the project pins,
 * showing its progress: the child and a promise of its exit status. */
function pnpm(args, cwd) {
  const execPath = process.env.npm_execpath;
  const options = { cwd, stdio: "inherit" };
  const child =
    execPath && /\.[cm]?js$/.test(execPath)
      ? spawn(process.execPath, [execPath, ...args], options)
      : // Windows runs corepack through its command file, which needs a
        // shell. The arguments are this script's own words.
        process.platform === "win32"
        ? spawn(`corepack pnpm ${args.join(" ")}`, { ...options, shell: true })
        : spawn("corepack", ["pnpm", ...args], options);
  const exited = new Promise((done, fail) => {
    child.once("error", fail);
    child.once("exit", (code, signal) => done(code ?? signal));
  });
  return { child, exited };
}

/** Runs `use` on a detached checkout of `commit` with its dependencies
 * installed, and removes the checkout afterwards, also when the run is
 * interrupted. */
async function withCheckout(commit, use) {
  // The real path: Vite serves only files below the root it was given, and
  // the files it resolves have their real path (macOS's temporary folder is
  // a link).
  const parent = await realpath(await mkdtemp(join(tmpdir(), "dure-ui-capture-")));
  const root = join(parent, "checkout");
  let removed = false;
  const remove = () => {
    if (removed) return;
    removed = true;
    const unlisted = git(["worktree", "remove", "--force", root], { allowFailure: true }) !== null;
    rmSync(parent, { recursive: true, force: true });
    // Git still lists the checkout if it could not remove it.
    if (!unlisted) git(["worktree", "prune"], { allowFailure: true });
  };
  let install = null;
  // Other listeners (the browser's) keep the process alive after a signal,
  // so this one ends the run: the install first, so nothing writes into the
  // checkout while it is removed.
  const interrupted = async (signal) => {
    if (install && install.child.exitCode === null && install.child.signalCode === null) {
      install.child.kill(signal);
      await install.exited.catch(() => {});
    }
    remove();
    process.exit(128 + constants.signals[signal]);
  };
  process.once("SIGINT", interrupted);
  process.once("SIGTERM", interrupted);
  try {
    git(["worktree", "add", "--detach", "--quiet", root, commit]);
    process.stdout.write(`Installing the dependencies of ${commit.slice(0, 12)} in a temporary checkout…\n`);
    install = pnpm(["install", "--frozen-lockfile", "--prefer-offline"], root);
    const status = await install.exited;
    if (status !== 0) throw new Error(`pnpm install ended with ${status} in the checkout of ${commit}.`);
    return await use(root);
  } finally {
    process.off("SIGINT", interrupted);
    process.off("SIGTERM", interrupted);
    remove();
  }
}

/** Loads the page until it rendered: a cold Vite cache answers
 * "504 Outdated Optimize Dep" while it bundles dependencies it just found. */
async function openRendered(page, url) {
  for (let attempt = 1; ; attempt += 1) {
    try {
      await page.goto(url, { waitUntil: "load", timeout: LOAD_TIMEOUT_MS });
      await page.waitForFunction(
        () =>
          (document.getElementById("root")?.childElementCount ?? 0) > 0 &&
          !document.getElementById("dure-boot-splash"),
        null,
        { timeout: RENDER_TIMEOUT_MS },
      );
      await page.waitForLoadState("networkidle");
      return;
    } catch (error) {
      if (attempt === LOAD_ATTEMPTS) {
        throw new Error(`${url} did not render in ${LOAD_ATTEMPTS} loads: ${error.message}`);
      }
    }
  }
}

/** Shows the page in `theme` through the app's own preference when the page
 * exposes the app store, and through the root class every page styles by. */
async function showTheme(page, theme) {
  await page.evaluate((theme) => {
    window.__DURE_STORE__?.getState().setUiPrefs({ theme });
    document.documentElement.classList.toggle("dark", theme === "dark");
  }, theme);
  await page.waitForLoadState("networkidle");
  await page.evaluate(
    () =>
      document.fonts.ready.then(
        () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))),
      ),
  );
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  if (dark !== (theme === "dark")) {
    throw new Error(`The page went back to ${dark ? "dark" : "light"} after it was set to ${theme}.`);
  }
}

/** Light and dark captures of `fixture` as the checkout at `root` renders it. */
async function captureCheckout({ browser, root, fixture, stage, outputRoot, cacheDir }) {
  const { server, origin } = await startFixtureViteServer({
    root,
    cacheDir,
    entries: [fixture.page],
    plugins: [createTauriStandInPlugin()],
  });
  try {
    const shots = [];
    for (const { scene, theme } of uiCaptureViews(fixture)) {
      const context = await browser.newContext({
        viewport: fixture.viewportForScene?.(scene) ?? fixture.viewport,
        deviceScaleFactor: 2,
        colorScheme: theme,
        locale: "en-US",
        timezoneId: "UTC",
        reducedMotion: "reduce",
      });
      try {
        const page = await context.newPage();
        const pageErrors = [];
        page.on("pageerror", (error) => pageErrors.push(String(error.message).slice(0, 500)));
        const query = scene === null ? "" : `?scene=${encodeURIComponent(scene)}`;
        await openRendered(page, `${origin}/${fixture.page}${query}`);
        await showTheme(page, theme);
        const file = resolve(outputRoot, uiCaptureFileName(stage, theme, scene));
        await page.screenshot({ path: file, animations: "disabled" });
        shots.push({ stage, scene, theme, file: relative(repoRoot, file), pageErrors });
      } finally {
        await context.close();
      }
    }
    return shots;
  } finally {
    await server.close();
  }
}

async function main() {
  let request;
  try {
    request = parseUiCaptureArguments(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 2;
    return;
  }
  if (request.help) {
    process.stdout.write(`${UI_CAPTURE_USAGE}\n`);
    return;
  }
  if (request.list) {
    process.stdout.write(`${uiCaptureFixtureList()}\n`);
    return;
  }

  const fixture = UI_CAPTURE_FIXTURES[request.fixture];
  const base = request.before === null ? null : beforeCommit(request.before.ref);
  requirePage(fixture.page, base);
  const stamp = new Date().toISOString().replaceAll(/[^0-9]/g, "").slice(0, 14);
  const outputRoot = resolve(captureRoot, `${request.fixture}-${stamp}`);
  await mkdir(outputRoot, { recursive: true });

  const browser = await chromium.launch();
  try {
    const shots = await captureCheckout({
      browser,
      root: repoRoot,
      fixture,
      stage: base === null ? null : "after",
      outputRoot,
      // One cache for this checkout, apart from the cache `pnpm dev` keeps.
      cacheDir: resolve(captureRoot, ".vite"),
    });
    if (base !== null) {
      shots.unshift(
        ...(await withCheckout(base, (root) =>
          captureCheckout({
            browser,
            root,
            fixture,
            stage: "before",
            outputRoot,
            cacheDir: resolve(root, "node_modules/.vite"),
          }),
        )),
      );
    }
    const report = { fixture: request.fixture, page: fixture.page, before: base, shots };
    await writeFile(resolve(outputRoot, "report.json"), `${JSON.stringify(report, null, 2)}\n`);

    process.stdout.write(`Captured ${request.fixture}${base ? ` before (${base.slice(0, 12)}) and after` : ""}:\n`);
    for (const shot of shots) process.stdout.write(`  ${shot.file}\n`);
    const errors = shots.flatMap((shot) =>
      shot.pageErrors.map(
        (message) =>
          `${[shot.stage ?? "current", shot.scene, shot.theme].filter(Boolean).join(" ")}: ${message}`,
      ),
    );
    if (errors.length > 0) {
      process.stdout.write(
        `The page reported ${errors.length} error${errors.length === 1 ? "" : "s"}; check that the images show what you expect:\n`,
      );
      for (const line of errors.slice(0, 5)) process.stdout.write(`  ${line.split("\n")[0]}\n`);
    }
  } finally {
    await browser.close();
  }
}

try {
  await main();
} catch (error) {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
}
