// Updates the installed Windows app through its own updater, as a person does,
// with a terminal open (#1954): the last kept build is offered the new installer,
// one press installs it, and the new version starts and finds the terminal. Then the
// uninstall leaves nothing of either version.
//
//   node scripts/qa/windows-update-smoke.mjs <folder with the kept installer> <folder with the new one>
//
// The app has no setting for its feed or its key, and gets none for this. So the
// machine stands in for the feed: its hosts file and its certificate store send
// the feed's address to this process. And because only a release can be signed
// with the release key, the installed copy's public key is replaced by that of a
// key made here for this one run. Everything else is the app as it was built. The
// public feed is never read. ./lib/windows-desktop.mjs says where this can run.
import fs from "node:fs";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import { RELEASE_FEEDS } from "../lib/release-feed.mjs";
import { compareVersions } from "../lib/release-version.mjs";
import {
  appProgram,
  attach,
  eventually,
  expect,
  hostProgram,
  installedVersion,
  installFolder,
  installerIn,
  newTerminal,
  powershell,
  run,
  runningPrograms,
  start,
  step,
  terminalHosts,
  uninstall,
} from "./lib/windows-desktop.mjs";

const kept = installerIn(process.argv[2]);
const next = installerIn(process.argv[3]);
if (compareVersions(next.version, kept.version) < 0) {
  console.log(`Dure ${next.version} is older than the kept ${kept.version}, so this is no update. Nothing is tested.`);
  process.exit(0);
}
const feed = new URL(RELEASE_FEEDS.beta.url);
const PACKAGE = "/next-setup.exe";
// The two builds can carry the same version; the app takes only a newer one.
const OFFERED = "999.0.0";
// A person can install into a folder of their own, with these names in it too.
const OWN_FILES = ["own.txt", String.raw`plugins\own\own.txt`, String.raw`resources\own.txt`];
// What an older version shipped and the new one doesn't: a whole folder, and a file in one that stays (#4747).
const DROPPED_FILES = [String.raw`plugins\beads\dropped.json`, String.raw`resources\hmux-remote\dropped\dropped.txt`];
const OLD_RUNTIME = "installed before the update";
const root = path.resolve(import.meta.dirname, "../..");
const folder = fs.mkdtempSync(path.join(os.tmpdir(), "dure-update-"));
const file = (name) => path.join(folder, name);

/** A key for this run, and the new installer's signature by it. */
function sign() {
  const signer = (...args) => run(process.execPath, [path.join(root, "node_modules/@tauri-apps/cli/tauri.js"), "signer", ...args]);
  signer("generate", "--ci", "--password", "", "--write-keys", file("updater.key"));
  signer("sign", "--private-key-path", file("updater.key"), "--password", "", next.file);
  return {
    publicKey: fs.readFileSync(file("updater.key.pub"), "utf8").trim(),
    signature: fs.readFileSync(`${next.file}.sig`, "utf8").trim(),
  };
}

/** Answers the feed's address on this machine, and counts what is fetched. */
async function serveFeed(signature) {
  run("openssl", [
    ...["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", `/CN=${feed.hostname}`],
    ...["-addext", `subjectAltName=DNS:${feed.hostname}`, "-keyout", file("feed.key"), "-out", file("feed.pem")],
  ]);
  run("certutil.exe", ["-addstore", "-f", "Root", file("feed.pem")]);
  fs.appendFileSync(path.join(process.env.SystemRoot, "System32/drivers/etc/hosts"), `\r\n127.0.0.1 ${feed.hostname}\r\n`);
  const manifest = JSON.stringify({
    channel: "beta",
    version: OFFERED,
    pub_date: new Date().toISOString(),
    platforms: { "windows-x86_64": { signature, url: new URL(PACKAGE, feed).href } },
  });
  const fetched = [];
  const server = https.createServer({ key: fs.readFileSync(file("feed.key")), cert: fs.readFileSync(file("feed.pem")) }, (request, response) => {
    fetched.push(request.url);
    if (request.url === feed.pathname) response.end(manifest);
    else if (request.url === PACKAGE) response.end(fs.readFileSync(next.file));
    else response.writeHead(404).end();
  });
  await new Promise((resolve, reject) => server.on("error", reject).listen(443, "127.0.0.1", resolve));
  return { fetched, close: () => server.close() };
}

function installKept(publicKey) {
  run(kept.file, ["/S"]);
  const config = JSON.parse(fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"));
  const releaseKey = config.plugins.updater.pubkey;
  expect(publicKey.length === releaseKey.length, "The key made for this run has another length than the release key");
  const program = fs.readFileSync(appProgram);
  const at = program.indexOf(releaseKey);
  expect(at >= 0 && program.indexOf(releaseKey, at + 1) < 0, "The kept build does not hold the release key once");
  program.write(publicKey, at, "latin1");
  fs.writeFileSync(appProgram, program);
  // Tells the runtime of the kept build from the new one, also when nothing in it changed.
  fs.appendFileSync(hostProgram, OLD_RUNTIME);
  for (const name of [...OWN_FILES, ...DROPPED_FILES]) {
    fs.mkdirSync(path.dirname(path.join(installFolder, name)), { recursive: true });
    fs.writeFileSync(path.join(installFolder, name), "not in the new version");
  }
}

const appProcess = () => /^dure\.exe \((\d+)\)$/m.exec(runningPrograms().join("\n"))?.[1];

/** Opens the update card from the side rail's mark and presses its button until the app is gone. One press does it;
 * the app asks for a second when it would interrupt the person. */
async function update({ page }, publicKey) {
  const before = appProcess();
  const button = page.getByRole("button", { name: /^(Install and restart|Restart Dure)$/ });
  // The mark counts the updates that wait, and names Dure's when that is the only one.
  const mark = page.getByRole("button", { name: /updates need action$/ }).or(page.getByRole("button", { name: `Dure ${OFFERED} is ready` }));
  // The app looks for an update 30 seconds after it started.
  await mark.click({ timeout: 60_000 });
  await button.first().waitFor();
  await eventually(
    "the updated app runs",
    async () => {
      if (await button.first().isEnabled({ timeout: 200 }).catch(() => false)) await button.first().click({ timeout: 1000 }).catch(() => {});
      const now = appProcess();
      return now !== undefined && now !== before;
    },
    120,
  );
  expect(installedVersion() === next.version, `Windows lists Dure ${installedVersion()}, not ${next.version}`);
  // Only the installed copy of the kept build holds this run's key.
  expect(!fs.readFileSync(appProgram).includes(publicKey), "The update kept the old app");
  expect(!fs.readFileSync(hostProgram).includes(OLD_RUNTIME), "The update kept the old terminal runtime");
}

let app;
let server;
try {
  const { publicKey, signature } = await step("Signed the new installer with a key of this run", sign);
  server = await serveFeed(signature);
  await step(`Installed the kept Dure ${kept.version}`, () => installKept(publicKey));
  app = await step("Started", start);
  await step("Opened a terminal", async () => {
    await newTerminal(app);
    await app.type("echo before-on-%OS%");
    await app.page.keyboard.press("Enter");
    await eventually("the command's output shows", async () => (await app.screen()).includes("before-on-Windows_NT"));
  });
  const [host] = terminalHosts();
  await step(`Updated to Dure ${next.version} from the app`, () => update(app, publicKey));
  expect(server.fetched.includes(PACKAGE), "The app did not fetch the installer from the local feed");
  expect(terminalHosts().join() === host, "The update ended the open terminal");
  app = await step("The new version shows its window", () => attach(appProcess()));
  await step("Found the terminal running and used it", async () => {
    await eventually("the terminal is back with what it showed", async () => (await app.screen()).includes("before-on-Windows_NT"));
    await app.type("echo after-on-%OS%");
    await app.page.keyboard.press("Enter");
    await eventually("the same terminal runs another command", async () => (await app.screen()).includes("after-on-Windows_NT"));
  });
  await step("Closed", app.close);
  await step("Uninstalled, with the updated app's terminal open and only the person's files left", () => uninstall(OWN_FILES));
} catch (error) {
  console.error(`Fetched from the local feed: ${server?.fetched.join(", ") || "nothing"}`);
  console.error(`Running from the install folder: ${runningPrograms().join(", ") || "nothing"}`);
  console.error(`Windows on the screen: ${powershell("(Get-Process | Where-Object MainWindowTitle | ForEach-Object { $_.Name + ': ' + $_.MainWindowTitle }) -join '; '")}`);
  await app?.describe().catch(() => {});
  throw error;
} finally {
  server?.close();
}
process.exit(0);
