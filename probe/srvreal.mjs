// dure's own functions on Windows against a real Linux server (Ubuntu in WSL, 127.0.0.1:2222). Throwaway keys.
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { installSshBackend, updateSshBackend } from "../cli/lib/backend-install.mjs";
import { sshBackendProfile } from "../scripts/lib/dure-cli-ssh-fixture.mjs";
import { catalogSource, removeSshProfile } from "../cli/lib/backend-profile-files.mjs";
import { loadBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { performBackendProfileRequest } from "../cli/lib/backend-transport.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "../cli/lib/backend-ssh-references.mjs";
const VERSION = process.argv[2], hide = (t) => String(t).replaceAll(process.env.USERNAME, "<user>");
const base = join(homedir(), "a server 50% 키"), home = join(base, ".dure"); mkdirSync(home, { recursive: true });
const environment = { DURE_HOME: home };
const key = join(base, "the key"); writeFileSync(key, readFileSync(join(homedir(), "from-server", "key")));
const [, keyType, blob] = readFileSync(join(homedir(), "from-server", "known"), "utf8").trim().split(" ");
const fingerprint = "SHA256:" + createHash("sha256").update(Buffer.from(blob, "base64")).digest("base64").replace(/=+$/, "");
const hostId = "host-a", profileId = "server";
const host = { id: hostId, name: "server", host: "127.0.0.1", port: 2222, user: "person", auth: "key", keyPath: key, trust: { state: "trusted", keys: [{ keyType, blob, fingerprint }] } };
writeFileSync(join(home, "backend-profiles.json"), catalogSource([sshBackendProfile({ id: "other" })]));
const load = () => loadBackendProfiles({ environment });
const given = { environment, packageVersion: VERSION, loadCatalog: load, lookupHost: async () => host, pinHostKeys: async () => null, onProgress: (p) => console.log("   ", hide(JSON.stringify(p)).slice(0, 200)) };
let failed = 0;
async function step(name, act) {
  const at = Date.now();
  try { const said = await act(); console.log(`ok   ${name} (${Date.now() - at} ms) ${hide(JSON.stringify(said) ?? "").slice(0, 500)}`); }
  catch (e) { failed++; console.log(`FAIL ${name} (${Date.now() - at} ms) ${e.code} ${hide(e.message).slice(0, 700)} cause ${hide(e.cause?.stack ?? "").slice(0, 900)}`); }
}
const ask = (operation = "backend.ping") => { const profile = load().profiles.find((p) => p.id === profileId); return performBackendProfileRequest(profile, { operation, body: { schemaVersion: 1 } }, { resolveSshReferences: (r) => resolveBackendSshReferencesFromEnvironment(r, environment) }); };
await step("install", async () => { const r = await installSshBackend({ profileId, hostId }, given); return [r.release, r.readiness, r.hostLinked, r.profile.id]; });
await step("ask it", async () => (await ask()).backend.generation);
await step("ask it 40 times, 8 at once", async () => { const t = []; for (let i = 0; i < 5; i++) await Promise.all(Array.from({ length: 8 }, async () => { const at = Date.now(); await ask(); t.push(Date.now() - at); })); t.sort((a, b) => a - b); return `middle ${t[20]} ms, slowest ${t.at(-1)} ms`; });
await step("update", async () => { const r = await updateSshBackend({ profileId }, given); return [r.release, r.readiness]; });
const root = (line) => spawnSync("wsl.exe", ["-d", "Ubuntu-24.04", "-u", "root", "--", "sh", "-c", line], { encoding: "utf8" });
await step("a server without curl gets the package from here", async () => { root("mv /usr/bin/curl /usr/bin/curl.away"); try { const r = await updateSshBackend({ profileId }, given); return [r.release, r.readiness.checked]; } finally { root("mv /usr/bin/curl.away /usr/bin/curl"); } });
if (process.env.SRV_REACH) await step("the app's own connection", async () => {
  const names = () => readdirSync(tmpdir()).filter((name) => name.startsWith("dure-ssh-material-"));
  const ran = spawnSync(process.env.SRV_REACH, [home, profileId], { encoding: "utf8" });
  console.log(hide(ran.stdout)); if (ran.status !== 0 || ran.stdout.includes("FAIL") || !ran.stdout.includes("from the server")) throw new Error(hide(ran.stderr) + ran.status);
  return names();
});
await step("a key the server doesn't know is explained", async () => {
  spawnSync("C:\\Windows\\System32\\OpenSSH\\ssh-keygen.exe", ["-q", "-t", "ed25519", "-N", "", "-f", join(base, "stranger")]);
  try { await installSshBackend({ profileId: "second", hostId: "host-b" }, { ...given, lookupHost: async () => ({ ...host, id: "host-b", keyPath: join(base, "stranger") }) }); } catch (e) { return [e.code, e.message]; }
  throw new Error("it connected");
});
await step("another server key is refused", async () => {
  const other = readFileSync(join(base, "stranger.pub"), "utf8").split(" ")[1], bad = { keyType, blob: other, fingerprint: "SHA256:" + createHash("sha256").update(Buffer.from(other, "base64")).digest("base64").replace(/=+$/, "") };
  try { await installSshBackend({ profileId: "second", hostId: "host-b" }, { ...given, lookupHost: async () => ({ ...host, id: "host-b", trust: { state: "trusted", keys: [bad] } }) }); } catch (e) { return [e.code, e.message]; }
  throw new Error("it connected");
});
await step("remove the profile", async () => removeSshProfile(profileId, { environment }));
console.log("left in the home:", readdirSync(home).sort().join(" "), "| backend-ssh:", readdirSync(join(home, "backend-ssh")).join(" "));
process.exit(failed ? 1 : 0);
