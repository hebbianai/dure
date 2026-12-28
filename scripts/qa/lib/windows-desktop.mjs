// What the smokes of the Windows installer share: the installed app, its window
// through WebView2's debugging port, and its terminals (#1954). Importing this
// changes a machine policy, so it refuses to load anywhere but on a GitHub-hosted
// Windows machine. The app uses its default folders, as a person's does: after an
// update Windows starts it without this process's variables.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "@playwright/test";

const { APPDATA, DURE_HOME, HMUX_DISCOVERY_ROOT, LOCALAPPDATA, USERPROFILE } = process.env;
if (process.platform !== "win32" || process.env.GITHUB_ACTIONS !== "true" || process.env.RUNNER_ENVIRONMENT !== "github-hosted") {
  throw new Error("This installs and removes Dure and sets a machine policy: it runs only on GitHub-hosted Windows.");
}
const dureHome = path.join(USERPROFILE, ".dure");
if (DURE_HOME || HMUX_DISCOVERY_ROOT || fs.existsSync(dureHome)) {
  throw new Error(`Unset DURE_HOME and HMUX_DISCOVERY_ROOT, and start without ${dureHome}.`);
}

/** The one installer in `folder`, and the version its name says it installs. */
export function installerIn(folder) {
  const names = fs.readdirSync(folder).filter((name) => name.endsWith("-setup.exe"));
  if (names.length !== 1) throw new Error(`Expected one installer in ${folder}, found: ${names.join(", ")}`);
  // Dure_<version>_x64-setup.exe
  return { file: path.resolve(folder, names[0]), version: names[0].split("_")[1] };
}

const PORT = 9222;
export const HOST_PROGRAM = "hmux-runtime.exe";
export const installFolder = path.join(LOCALAPPDATA, "Dure");
export const appProgram = path.join(installFolder, "dure.exe");
export const startMenuEntry = path.join(APPDATA, "Microsoft/Windows/Start Menu/Programs/Dure.lnk");
export const UNINSTALL_KEY = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Dure`;
/** What gets the app clicks on its notifications in the notification centre. */
const NOTIFIES_KEY = String.raw`HKCU\Software\Classes\AppUserModelId\io.hebbian.ade`;

export const run = (program, args) => execFileSync(program, args, { encoding: "utf8", timeout: 120_000 });
export const powershell = (command) => run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", command]).trim();
const succeeds = (program, args) => {
  try {
    execFileSync(program, args, { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
};
export const uninstallerRuns = () =>
  powershell(`(Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^(uninstall|Un|Au)(_.*)?\\.exe$' }).ProcessId`) !== "";
export const listedAsInstalled = () => succeeds("reg.exe", ["query", UNINSTALL_KEY]);
/** The running programs whose file is in the install folder, as "name (process ID)". */
export const runningPrograms = () =>
  powershell(
    `Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like '${installFolder}\\*' } | ForEach-Object { "$($_.Name) ($($_.ProcessId))" }`,
  )
    .split(/\r?\n/)
    .filter(Boolean);
/** The process IDs of the open terminals' Hosts. The app also starts the same
 * program every few seconds for a moment, to look for terminals. */
export const terminalHosts = () =>
  powershell(
    `Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like '*internal-hmux-windows-host*' -and $_.Name -like 'hmux-runtime*' } | ForEach-Object { $_.ProcessId }`,
  )
    .split(/\r?\n/)
    .filter(Boolean);
/** The files below `folder`, or none when it doesn't exist. */
const filesIn = (folder) =>
  fs.existsSync(folder)
    ? fs.readdirSync(folder, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile())
    : [];

export function expect(condition, failure) {
  if (!condition) throw new Error(failure);
}

/** What `observe` answers once it answers something. */
export async function eventually(expected, observe, seconds = 30) {
  const deadline = Date.now() + seconds * 1000;
  for (;;) {
    const seen = await observe();
    if (seen) return seen;
    if (Date.now() >= deadline) throw new Error(`Not within ${seconds} seconds: ${expected}`);
    await delay(250);
  }
}

/** Starts the installed app and answers its window, once a person could see it. */
export async function start() {
  const child = spawn(appProgram, [], { detached: true, stdio: "ignore" });
  child.unref();
  const app = await attach(child.pid);
  return {
    ...app,
    async close() {
      await app.close();
      await eventually("the app's exit code is known", () => child.exitCode !== null, 5);
      expect(child.exitCode === 0, `The app ended with ${child.exitCode} when its window was closed`);
    },
  };
}

/** The window of the app that runs as process `id`, once a person could see it. */
export async function attach(id) {
  await eventually(
    "the app shows a window",
    () => powershell(`(Get-Process -Id ${id}).MainWindowHandle`) !== "0",
    15,
  );
  const browser = await eventually("the app's window answers on its debugging port", () =>
    chromium.connectOverCDP(`http://127.0.0.1:${PORT}`).catch(() => undefined),
  );
  const page = await eventually("the app has a page", () =>
    browser.contexts().flatMap((context) => context.pages())[0],
  );
  // What the app says about a terminal it could not open; its notice is gone
  // by the time this gives up.
  const errors = [];
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  const terminal = page.locator('[data-testid="structured-terminal-viewport"]').last();
  const screen = async () =>
    (await terminal.count()) > 0 ? (await terminal.innerText()).replaceAll("\u00a0", " ") : "";
  return {
    page,
    terminal,
    screen,
    async type(text) {
      await page.locator("textarea").last().focus();
      await page.keyboard.type(text);
    },
    /** Closes the window as its close button does, and waits for the app to end. */
    async close() {
      await browser.close();
      expect(
        powershell(`(Get-Process -Id ${id}).CloseMainWindow()`) === "True",
        "The app's window took no request to close",
      );
      await eventually(
        "the app ends after its window was closed",
        () => powershell(`(Get-Process -Id ${id} -ErrorAction SilentlyContinue).Id`) === "",
        20,
      );
    },
    async describe() {
      console.error(`The window's errors:\n${errors.join("\n")}`);
      console.error(`The terminal's screen: ${JSON.stringify(await screen())}`);
      console.error(`The window's error notices: ${JSON.stringify(await page.getByRole("alert").allInnerTexts())}`);
    },
  };
}

export const hostProgram = path.join(installFolder, HOST_PROGRAM);
export async function newTerminal({ page, screen }) {
  await page.getByRole("button").first().waitFor();
  const before = terminalHosts().length;
  await page.keyboard.press("Control+P");
  await page.keyboard.type("Open new terminal");
  // The command itself: Enter runs whatever is on top while results load.
  await page.getByRole("option", { name: "Open new terminal" }).click();
  await eventually("a new terminal runs", () => terminalHosts().length === before + 1);
  // The pane of an ended terminal stays, with what it showed.
  await eventually("the new terminal shows its prompt", async () => {
    const shown = await screen();
    return shown.includes(">") && !shown.includes("still-on");
  });
}

/** Uninstalls Dure. `own` are the person's files in the install folder, the only thing that may stay there. */
export async function uninstall(own = []) {
  // What the person made and what the app remembers.
  const kept = [dureHome, path.join(LOCALAPPDATA, "io.hebbian.ade")];
  for (const folder of kept) expect(filesIn(folder).length > 0, `The app kept nothing in ${folder}`);
  const notifies = powershell(`(Get-ItemProperty 'Registry::${NOTIFIES_KEY.replace("HKCU", "HKEY_CURRENT_USER")}').IconUri`);
  expect(fs.existsSync(notifies), `Dure's notifications have no picture: ${notifies || "nothing registered"}`);
  run(path.join(installFolder, "uninstall.exe"), ["/S"]);
  // The uninstaller goes on from a copy of itself after this returns.
  await eventually("Windows no longer lists Dure", () => !listedAsInstalled(), 60);
  await eventually("the uninstaller ends", () => !uninstallerRuns());
  // The files and the folders they are in.
  const allowed = new Set(own.flatMap((file) => file.split("\\").map((_, at, parts) => parts.slice(0, at + 1).join("\\"))));
  const left = () => {
    try {
      return fs.readdirSync(installFolder, { recursive: true }).filter((name) => !allowed.has(name));
    } catch {
      // Gone, or a folder in it went while it was read.
      return fs.existsSync(installFolder) ? ["(changing)"] : [];
    }
  };
  try {
    await eventually(
      own.length > 0 ? "only the person's files are left" : "the install folder is gone",
      () => left().length === 0 && (own.length > 0 || !fs.existsSync(installFolder)),
      20,
    );
  } catch (error) {
    throw new Error(`Left in ${installFolder}: ${left().join(", ")}; still running: ${runningPrograms().join(", ")}`, { cause: error });
  }
  for (const name of own) expect(fs.existsSync(path.join(installFolder, name)), `Uninstalling removed the person's ${name}`);
  expect(terminalHosts().length === 0, "Uninstalling left a terminal running");
  expect(runningPrograms().length === 0, `Still running: ${runningPrograms().join(", ")}`);
  expect(!fs.existsSync(startMenuEntry), "The Start menu still has an entry for Dure");
  expect(!succeeds("reg.exe", ["query", NOTIFIES_KEY]), "Uninstalling left Dure registered for notifications");
  // What the app puts elsewhere: the command line with the backend, and the
  // programs that terminals and Claude's Chat run.
  const share = path.join(USERPROFILE, ".local", "share");
  const elsewhere = [path.join(share, "hebbian-ide-cli"), path.join(share, "hmux"), path.join(dureHome, "runtimes"), path.join(LOCALAPPDATA, "hebbian-ide-cli")];
  expect(elsewhere.every((folder) => !fs.existsSync(folder)), `Uninstalling left ${elsewhere.filter((folder) => fs.existsSync(folder)).join(", ")}`);
  const running = powershell(
    `Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like '${share}\\*' -or $_.ExecutablePath -like '${dureHome}\\*' } | ForEach-Object { "$($_.Name) ($($_.ProcessId))" }`,
  );
  expect(running === "", `Uninstalling left running: ${running}`);
  for (const folder of kept) expect(filesIn(folder).length > 0, `Uninstalling removed the person's ${folder}`);
}

// Only a policy opens the debugging port: the app's own arguments win over
// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS.
run("reg.exe", [
  "add",
  String.raw`HKLM\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments`,
  ...["/v", "dure.exe", "/d", `--remote-debugging-port=${PORT}`, "/f"],
]);

// On a new machine PowerShell's own first start takes about 9 seconds, which
// would count as the app's.
powershell("$null");

export const step = async (name, action) => {
  const began = Date.now();
  const result = await action();
  console.log(`${name}: ${((Date.now() - began) / 1000).toFixed(1)} s`);
  return result;
};

/** The version Windows lists as installed. */
export const installedVersion = () =>
  run("reg.exe", ["query", UNINSTALL_KEY, "/v", "DisplayVersion"]).trim().split(/\s+/).at(-1);
