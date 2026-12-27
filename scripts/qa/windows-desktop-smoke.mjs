// Goes a person's way with the Windows installer, on a hosted Windows machine:
// installs it without choices, starts the app, opens a terminal, closes the app,
// installs it again over that terminal and finds it still running, and uninstalls
// it with terminals open, first cancelling at the warning about them (#1954).
//
//   node scripts/qa/windows-desktop-smoke.mjs <folder with one *-setup.exe>
//
// DURE_HOME and HMUX_DISCOVERY_ROOT name folders that don't exist yet. It
// changes a machine policy and the account's installed app, so it runs only on a
// GitHub-hosted machine.
//
// Nothing else opens a terminal on Windows (#2515): a compile check and a cold
// launch both pass while none opens. The app's own window is driven through
// WebView2's debugging port.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "@playwright/test";

const { APPDATA, DURE_HOME, HMUX_DISCOVERY_ROOT, LOCALAPPDATA } = process.env;
if (process.platform !== "win32" || process.env.GITHUB_ACTIONS !== "true" || process.env.RUNNER_ENVIRONMENT !== "github-hosted") {
  throw new Error("This installs and removes Dure and sets a machine policy: it runs only on GitHub-hosted Windows.");
}
if (!DURE_HOME || !HMUX_DISCOVERY_ROOT || fs.existsSync(DURE_HOME) || fs.existsSync(HMUX_DISCOVERY_ROOT)) {
  throw new Error("Set DURE_HOME and HMUX_DISCOVERY_ROOT to folders that don't exist yet.");
}

const installers = fs.readdirSync(process.argv[2]).filter((name) => name.endsWith("-setup.exe"));
if (installers.length !== 1) throw new Error(`Expected one installer, found: ${installers.join(", ")}`);
const installer = path.resolve(process.argv[2], installers[0]);
// The installer's name carries the version it installs: Dure_<version>_x64-setup.exe.
const version = installers[0].split("_")[1];

const PORT = 9222;
const HOST_PROGRAM = "hmux-runtime.exe";
const installFolder = path.join(LOCALAPPDATA, "Dure");
const appProgram = path.join(installFolder, "dure.exe");
const startMenuEntry = path.join(APPDATA, "Microsoft/Windows/Start Menu/Programs/Dure.lnk");
const UNINSTALL_KEY = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Dure`;

const run = (program, args) => execFileSync(program, args, { encoding: "utf8", timeout: 120_000 });
const powershell = (command) => run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", command]).trim();
const succeeds = (program, args) => {
  try {
    execFileSync(program, args, { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
};
const uninstallerRuns = () =>
  powershell(`(Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^(uninstall|Un|Au)(_.*)?\\.exe$' }).ProcessId`) !== "";
const listedAsInstalled = () => succeeds("reg.exe", ["query", UNINSTALL_KEY]);
/** The running programs whose file is in the install folder, as "name (process ID)". */
const runningPrograms = () =>
  powershell(
    `Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like '${installFolder}\\*' } | ForEach-Object { "$($_.Name) ($($_.ProcessId))" }`,
  )
    .split(/\r?\n/)
    .filter(Boolean);
/** The process IDs of the open terminals' Hosts. The app also starts the same
 * program every few seconds for a moment, to look for terminals. */
const terminalHosts = () =>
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

function expect(condition, failure) {
  if (!condition) throw new Error(failure);
}

/** What `observe` answers once it answers something. */
async function eventually(expected, observe, seconds = 30) {
  const deadline = Date.now() + seconds * 1000;
  for (;;) {
    const seen = await observe();
    if (seen) return seen;
    if (Date.now() >= deadline) throw new Error(`Not within ${seconds} seconds: ${expected}`);
    await delay(250);
  }
}

/** Starts the installed app and answers its window, once a person could see it. */
async function start() {
  const child = spawn(appProgram, [], { detached: true, stdio: "ignore" });
  child.unref();
  await eventually(
    "the app shows a window",
    () => powershell(`(Get-Process -Id ${child.pid}).MainWindowHandle`) !== "0",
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
        powershell(`(Get-Process -Id ${child.pid}).CloseMainWindow()`) === "True",
        "The app's window took no request to close",
      );
      await eventually("the app ends after its window was closed", () => child.exitCode !== null, 20);
      expect(child.exitCode === 0, `The app ended with ${child.exitCode} when its window was closed`);
    },
    async describe() {
      console.error(`The window's errors:\n${errors.join("\n")}`);
      console.error(`The terminal's screen: ${JSON.stringify(await screen())}`);
      console.error(`The window's error notices: ${JSON.stringify(await page.getByRole("alert").allInnerTexts())}`);
    },
  };
}

const hostProgram = path.join(installFolder, HOST_PROGRAM);
const MARK = "installed first";

/** Installs as an update does, over a Dure that is there and its open terminal. */
function installAgain() {
  const before = terminalHosts();
  expect(before.length === 1, `Open terminals to install over: ${before.length}, not 1`);
  run(installer, ["/S"]);
  expect(!fs.readFileSync(hostProgram).includes(MARK), `The installer did not replace ${HOST_PROGRAM}`);
  expect(terminalHosts().join() === before.join(), "Installing ended the open terminal");
}

/** Uninstalls with windows, as a person does, and answers its warning with
 * Cancel. /P only skips the pages before it. */
async function cancelUninstall() {
  const before = terminalHosts();
  spawn(path.join(installFolder, "uninstall.exe"), ["/P"], { stdio: "ignore" });
  const warning = await eventually("the uninstaller warns about open terminals", () =>
    powershell(`
      Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
      Add-Type -Namespace Smoke -Name User32 -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr command, IntPtr control);'
      $ui = [Windows.Automation.AutomationElement]
      $all = [Windows.Automation.Condition]::TrueCondition
      foreach ($window in $ui::RootElement.FindAll('Children', $all)) {
        $parts = @($window.FindAll('Descendants', $all))
        $text = $parts | Where-Object { $_.Current.Name -like 'Terminals still open*' } | Select-Object -First 1
        if (-not $text) { continue }
        $box = [Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($text)
        $text.Current.Name
        # What a press of its Cancel button sends: WM_COMMAND with IDCANCEL.
        [void][Smoke.User32]::PostMessage([IntPtr]$box.Current.NativeWindowHandle, 0x111, [IntPtr]2, [IntPtr]::Zero)
        break
      }`),
  );
  expect(warning.includes(`open in Dure: ${before.length}`), `${before.length} terminals are open, but it says: ${warning}`);
  await eventually("the uninstaller ends", () => !uninstallerRuns());
  expect(terminalHosts().join() === before.join(), "Cancelling the uninstall ended a terminal");
  expect(listedAsInstalled() && fs.existsSync(appProgram) && fs.existsSync(hostProgram), "Cancelling the uninstall removed Dure");
}

function install() {
  expect(!fs.existsSync(installFolder), `Dure is already installed: ${installFolder}`);
  run(installer, ["/S"]);
  for (const program of ["dure.exe", HOST_PROGRAM, "hmux.exe"]) {
    expect(fs.existsSync(path.join(installFolder, program)), `Not installed: ${program}`);
  }
  expect(fs.existsSync(startMenuEntry), "The Start menu has no entry for Dure");
  expect(
    run("reg.exe", ["query", UNINSTALL_KEY, "/v", "DisplayVersion"]).includes(version),
    `Windows doesn't list Dure ${version} as installed`,
  );
  const build = JSON.parse(run(path.join(installFolder, HOST_PROGRAM), ["--no-autostart", "hmux-build-info"]));
  expect(build.productProfile === "structured-terminal-v1", `Wrong Hmux runtime: ${JSON.stringify(build)}`);
  expect(
    run(path.join(installFolder, "hmux.exe"), ["--help"]).includes("Attach to and inspect Hmux sessions"),
    "The installed hmux.exe does not answer",
  );
  // The later installation brings the same bytes, so this tells the two apart.
  fs.appendFileSync(hostProgram, MARK);
}

async function newTerminal({ page, screen }) {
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

async function openTerminal(app) {
  await newTerminal(app);
  const { page, terminal, screen, type } = app;
  // The typed line differs from what it prints, so an echo of it does not pass.
  await type("echo ran-on-%OS%");
  await page.keyboard.press("Enter");
  await eventually("the command's output shows", async () => (await screen()).includes("ran-on-Windows_NT"));

  // The drop is the window's own drag event, as a drop from Explorer gives
  // it: no mouse drag reaches a hosted runner's desktop. cmd.exe prints the
  // file by the path the drop typed, so a path it can't open, or one quoted
  // the way it doesn't read, does not pass (#2521).
  await page.keyboard.type("type ");
  const dropped = await page.evaluateHandle(() => {
    const transfer = new DataTransfer();
    transfer.items.add(new File(["dropped-file-opened"], "dropped.txt", { type: "text/plain" }));
    return transfer;
  });
  await terminal.dispatchEvent("drop", { dataTransfer: dropped });
  // A long path wraps onto the next row.
  await eventually("the dropped file's path is typed", async () =>
    (await screen()).replaceAll("\n", "").includes("0-dropped.txt"),
  );
  await page.keyboard.press("Enter");
  await eventually("cmd.exe prints the dropped file", async () => (await screen()).includes("dropped-file-opened"));
}

async function findTerminalAgain({ page, screen, type }) {
  await eventually("the terminal is back with what it showed", async () =>
    (await screen()).includes("dropped-file-opened"),
  );
  await type("echo still-on-%OS%");
  await page.keyboard.press("Enter");
  await eventually("the same terminal runs another command", async () =>
    (await screen()).includes("still-on-Windows_NT"),
  );
}

async function uninstall() {
  // What the person made and what the app remembers.
  const kept = [DURE_HOME, path.join(LOCALAPPDATA, "io.hebbian.ade")];
  for (const folder of kept) expect(filesIn(folder).length > 0, `The app kept nothing in ${folder}`);
  run(path.join(installFolder, "uninstall.exe"), ["/S"]);
  // The uninstaller goes on from a copy of itself after this returns.
  await eventually("Windows no longer lists Dure", () => !listedAsInstalled(), 60);
  try {
    await eventually("the install folder is gone", () => !fs.existsSync(installFolder), 20);
  } catch (error) {
    const left = filesIn(installFolder).map(({ name }) => name).join(", ");
    throw new Error(`Left in ${installFolder}: ${left}; still running: ${runningPrograms().join(", ")}`, { cause: error });
  }
  expect(terminalHosts().length === 0, "Uninstalling left a terminal running");
  expect(runningPrograms().length === 0, `Still running: ${runningPrograms().join(", ")}`);
  expect(!fs.existsSync(startMenuEntry), "The Start menu still has an entry for Dure");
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

let app;
const step = async (name, action) => {
  const began = Date.now();
  const result = await action();
  console.log(`${name}: ${((Date.now() - began) / 1000).toFixed(1)} s`);
  return result;
};
try {
  await step(`Installed Dure ${version}`, install);
  app = await step("Started", start);
  await step("Opened a terminal, ran a command and opened a dropped file", () => openTerminal(app));
  await step("Closed", app.close);
  expect(terminalHosts().length === 1, "Closing the app ended the terminal");
  await step("Installed again over the open terminal", installAgain);
  app = await step("Started again", start);
  await step("Found the terminal running and used it", () => findTerminalAgain(app));
  await step("Opened another terminal, ended it, and opened a third", async () => {
    await newTerminal(app);
    await app.type("exit");
    await app.page.keyboard.press("Enter");
    // The pane of an ended shell stays, so its Host process tells.
    await eventually("the terminal's Host ends with its shell", () => terminalHosts().length === 1);
    await newTerminal(app);
  });
  await step("Closed again", app.close);
  // One of the two runs the program that the second installation moved aside.
  await step("Cancelled an uninstall at its warning", cancelUninstall);
  await step("Uninstalled with terminals open, with nothing left behind and the person's data kept", uninstall);
} catch (error) {
  console.error(`Running from the install folder: ${runningPrograms().join(", ") || "nothing"}`);
  // A window that is gone can't be asked.
  await app?.describe().catch(() => {});
  throw error;
}
