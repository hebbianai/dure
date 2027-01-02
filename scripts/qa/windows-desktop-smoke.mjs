// Goes a person's way with the Windows installer, on a hosted Windows machine:
// installs it without choices, starts the app and its backend, opens a terminal, closes the app,
// installs it again over that terminal and finds it still running, sees that Dure
// keeps its folder closed to other accounts, and uninstalls it with terminals
// open, first cancelling at the warning about them (#1954).
//
//   node scripts/qa/windows-desktop-smoke.mjs <folder with one *-setup.exe>
//
// It changes a machine policy and the account's installed app, so it runs only on
// a GitHub-hosted machine (./lib/windows-desktop.mjs).
//
// Nothing else opens a terminal on Windows (#2515): a compile check and a cold
// launch both pass while none opens. The app's own window is driven through
// WebView2's debugging port.
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { appHostTools, requireHostToolTriples } from "../lib/host-tools.mjs";
import {
  appProgram,
  eventually,
  expect,
  HOST_PROGRAM,
  hostProgram,
  installedVersion,
  installerIn,
  installFolder,
  listedAsInstalled,
  newTerminal,
  powershell,
  run,
  runningPrograms,
  start,
  startMenuEntry,
  step,
  terminalHosts,
  uninstall,
  uninstallerRuns,
} from "./lib/windows-desktop.mjs";

const { file: installer, version } = installerIn(process.argv[2]);

const MARK = "installed first";

const dureHome = path.join(process.env.USERPROFILE, ".dure");
const EVERYONE = "*S-1-1-0";
const OLDER_FILE = path.join("made-by-an-older-dure", "state.json");

/** Another program lets its accounts read what is in the profile, as an agent's
 * sandbox does. When Dure starts, it closes all it has there. Most of what it
 * makes is closed from the start, so something made without an access list of
 * its own, as older versions did, shows that. */
function letOthersRead() {
  const file = path.join(dureHome, OLDER_FILE);
  fs.mkdirSync(path.dirname(file));
  fs.writeFileSync(file, "{}");
  run("icacls.exe", [dureHome, "/grant", `${EVERYONE}:(OI)(CI)(RX)`, "/Q"]);
  const open = openToOthers();
  expect(open.includes(OLDER_FILE), `${OLDER_FILE} is not open to others, so the next step proves nothing: ${open.join(", ") || "nothing is"}`);
}

/** The entries of Dure's folder that name everyone in their list. */
function openToOthers() {
  return run("icacls.exe", [path.join(dureHome, "*"), "/findsid", EVERYONE, "/T", "/C", "/L"])
    .split(/\r?\n/)
    .map((line) => line.indexOf(dureHome) >= 0 && line.slice(line.indexOf(dureHome) + dureHome.length + 1))
    .filter(Boolean)
    .map((entry) => entry.replace(/\.$/, ""));
}

async function closedToOthers() {
  await eventually("everything in Dure's folder is closed to other accounts", () => {
    const open = openToOthers();
    if (open.length > 0) console.log(`Open to others: ${open.slice(0, 20).join(", ")}`);
    return open.length === 0;
  });
  // The uninstall has to find the app's own files kept, not this one.
  fs.rmSync(path.dirname(path.join(dureHome, OLDER_FILE)), { recursive: true });
}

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
        $text = $parts | Where-Object { $_.Current.Name -like 'Terminals and agents still open*' } | Select-Object -First 1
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
  expect(installedVersion() === version, `Windows doesn't list Dure ${version} as installed`);
  const build = JSON.parse(run(path.join(installFolder, HOST_PROGRAM), ["--no-autostart", "hmux-build-info"]));
  expect(build.productProfile === "structured-terminal-v1", `Wrong Hmux runtime: ${JSON.stringify(build)}`);
  expect(
    run(path.join(installFolder, "hmux.exe"), ["--help"]).includes("Attach to and inspect Hmux sessions"),
    "The installed hmux.exe does not answer",
  );
  // A release's app downloads what it sets up on an SSH host from that release.
  if (process.env.PUBLISHED_HOST_TOOLS === "true") {
    const listed = appHostTools(path.join(installFolder, "resources", "hmux-remote"));
    requireHostToolTriples(Object.keys(listed), { publishes: false });
    for (const [triple, list] of Object.entries(listed)) {
      expect(list.version === version, `The list for ${triple} names ${list.version}, the app is ${version}`);
    }
  }
  // The later installation brings the same bytes, so this tells the two apart.
  fs.appendFileSync(hostProgram, MARK);
}

/** At its first start the app installs its package, and starts the backend from it.
 * Terminals work without them, so nothing else here notices when it refuses. */
async function backendRuns() {
  const [build] = fs.readdirSync(path.join(installFolder, "resources", "dure-cli", "versions"));
  const installed = path.join(process.env.USERPROFILE, ".local", "share", "hebbian-ide-cli", "versions", build);
  await eventually(
    `the backend runs from ${installed}`,
    () => powershell(`(Get-CimInstance Win32_Process -Filter "Name='dure-control-plane.exe'" | Where-Object { $_.ExecutablePath -like '${installed}\\*' }).ProcessId`) !== "",
    60,
  );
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

let app;
try {
  await step(`Installed Dure ${version}`, install);
  app = await step("Started", start);
  await step("Installed its command line and started the backend from it", backendRuns);
  await step("Opened a terminal, ran a command and opened a dropped file", () => openTerminal(app));
  await step("Closed", app.close);
  expect(terminalHosts().length === 1, "Closing the app ended the terminal");
  await step("Installed again over the open terminal", installAgain);
  await step("Let another program's accounts read Dure's folder", letOthersRead);
  app = await step("Started again", start);
  await step("Found the terminal running and used it", () => findTerminalAgain(app));
  await step("Dure closed all that is in its folder", closedToOthers);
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
