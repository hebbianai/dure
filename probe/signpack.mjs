// The steps of the release workflow's signing job with a certificate made here and thrown away with the machine: unpack, sign and pack, check.
// Then each thing the check has to refuse.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { parse } from "yaml";
const { sign } = parse(readFileSync(".github/workflows/windows-release.yml", "utf8")).jobs;
const step = (name) => sign.steps.find((each) => each.name === name).run;
const temp = process.env.RUNNER_TEMP;
let wrong = 0;
const pwsh = (name, text, refusal) => {
  const file = join(temp, `${name}.ps1`);
  writeFileSync(file, `$ErrorActionPreference = "Stop"\n${text}`);
  const { status, stdout, stderr } = spawnSync("pwsh", ["-NoProfile", "-File", file], { encoding: "utf8", maxBuffer: 1 << 28 });
  const said = (stdout + stderr).replace(/\x1b\[[0-9;]*m/g, "");
  const right = refusal ? status !== 0 && said.replace(/\s*\|\s*|\s+/g, " ").includes(refusal) : status === 0;
  console.log(`== ${name}: ${status} ${right ? "as expected" : "## NOT AS EXPECTED"}\n${said.slice(refusal ? -500 : -6000)}`);
  if (!right) wrong++;
  return right;
};
const at = (folder) => readdirSync(folder).find((name) => name.endsWith("-setup.exe"));
// The tested installer may be an earlier version's.
const version = /_(\d+\.\d+\.\d+)_/.exec(at(join(temp, "unsigned")))[1];
const config = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
writeFileSync("src-tauri/tauri.conf.json", JSON.stringify({ ...config, version }, null, 2));
if (!pwsh("unpack", step("Unpack the tested programs where Tauri packs them from"))) process.exit(1);
if (!pwsh("certificate", `
$c = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=Throwaway" -CertStoreLocation Cert:\\LocalMachine\\My
$f = Join-Path $env:RUNNER_TEMP c.cer; Export-Certificate -Cert $c -FilePath $f | Out-Null
Import-Certificate $f -CertStoreLocation Cert:\\LocalMachine\\Root | Out-Null
Import-Certificate $f -CertStoreLocation Cert:\\LocalMachine\\TrustedPublisher | Out-Null
(Get-Item "C:\\Program Files (x86)\\Windows Kits\\10\\bin\\10.*\\x64\\signtool.exe" | Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1).FullName | Set-Content (Join-Path $env:RUNNER_TEMP "signtool.txt")
$c.Thumbprint | Set-Content (Join-Path $env:RUNNER_TEMP "thumb.txt")`)) process.exit(1);
// The workflow's own step, with this certificate in place of Azure's.
const signing = step("Sign the programs and pack the installer again");
const azure = /\$sign = @\([^]*?\$account\)\n/;
if (!azure.test(signing)) throw new Error("the workflow changed");
if (!pwsh("sign", signing.replace(azure, () => '$sign = @($signtool, "sign", "/sm", "/fd", "SHA256", "/tr", "http://timestamp.acs.microsoft.com", "/td", "SHA256", "/sha1", (Get-Content (Join-Path $env:RUNNER_TEMP thumb.txt)))\n'))) process.exit(1);
const check = step("Check every signature");
pwsh("check", check);
if (process.env.JOBS?.includes("just-sign")) process.exit(wrong ? 1 : 0);
// The check as it was before, on the same installer.
const before = parse(readFileSync("probe/signold.yml", "utf8")).jobs.sign.steps.find((each) => each.name === "Check every signature").run;
pwsh("before", before.replace('"signed"', '"signed-before"'), "Not the resources that were tested");
// Again, on what was unpacked, with one thing changed each time.
const unpack = /  7z x \$setup[^\n]*\n[^\n]*\n|7z x \$setup[^\n]*\n[^\n]*\n/;
if (!unpack.test(check)) throw new Error("the workflow changed");
const again = check.replace(unpack, "");
const packedAt = '$packed = Join-Path $env:RUNNER_TEMP "signed"; $cli = (Get-Item "$packed\\resources\\dure-cli\\versions\\*").FullName; $test = $cli.Replace($packed, (Join-Path $env:RUNNER_TEMP "programs"))\n';
const signIt = (file) => `& (Get-Content (Join-Path $env:RUNNER_TEMP signtool.txt)) sign /sm /fd SHA256 /sha1 (Get-Content (Join-Path $env:RUNNER_TEMP thumb.txt)) ${file} | Out-Null\n`;
const tries = [
  ["module-without-signature", 'Copy-Item "$env:RUNNER_TEMP\\programs\\hmux.exe" "$cli\\bin\\one.node"; Copy-Item "$env:RUNNER_TEMP\\programs\\hmux.exe" "$test\\bin\\one.node"', "one.node", 'Remove-Item "$cli\\bin\\one.node", "$test\\bin\\one.node"'],
  ["archive", 'Compress-Archive "$cli\\bin\\dure.exe" "$cli\\bin\\a.zip"; Move-Item "$cli\\bin\\a.zip" "$cli\\bin\\a.dat"; Copy-Item "$cli\\bin\\a.dat" "$test\\bin"', "Nobody checks the programs in an archive", 'Remove-Item "$cli\\bin\\a.dat", "$test\\bin\\a.dat"'],
  ["tar", '& "$env:SystemRoot\\System32\\tar.exe" -cf "$cli\\bin\\b.dat" -C "$cli\\bin" dure.exe; Copy-Item "$cli\\bin\\b.dat" "$test\\bin"', "Nobody checks the programs in an archive", 'Remove-Item "$cli\\bin\\b.dat", "$test\\bin\\b.dat"'],
  ["another-node", `Copy-Item "$cli\\bin\\node.exe" "$env:RUNNER_TEMP\\node.kept"\n${signIt('"$cli\\bin\\node.exe"')}`, "Not the Node that was tested", 'Copy-Item "$env:RUNNER_TEMP\\node.kept" "$cli\\bin\\node.exe"'],
  ["no-timestamp", `Copy-Item "$cli\\bin\\dure.exe" "$env:RUNNER_TEMP\\dure.kept"; Copy-Item "$test\\bin\\dure.exe" "$cli\\bin\\dure.exe"\n${signIt('"$cli\\bin\\dure.exe"')}`, "Not signed with a timestamp", 'Copy-Item "$env:RUNNER_TEMP\\dure.kept" "$cli\\bin\\dure.exe"'],
  // A program with a maker's valid signature, the same in the tested tree: only Node's maker counts, and only for node.exe.
  ["another-maker", '$n = 0; foreach ($d in $cli, $test) { Copy-Item "$d\\bin\\dure.exe" "$env:RUNNER_TEMP\\kept$n"; $n++; Copy-Item "$cli\\bin\\node.exe" "$d\\bin\\dure.exe" }', "Not signed by CN=Throwaway", '$n = 0; foreach ($d in $cli, $test) { Move-Item -Force "$env:RUNNER_TEMP\\kept$n" "$d\\bin\\dure.exe"; $n++ }'],
  ["node-of-another", '$other = "$env:ProgramFiles\\PowerShell\\7\\pwsh.exe"; $g = Get-AuthenticodeSignature $other; Write-Output "$($g.Status) $($g.SignatureType) $($g.SignerCertificate.Subject)"; $n = 0; foreach ($d in $cli, $test) { Copy-Item "$d\\bin\\node.exe" "$env:RUNNER_TEMP\\kept$n"; $n++; Copy-Item $other "$d\\bin\\node.exe" }', "Not signed by CN=OpenJS Foundation", '$n = 0; foreach ($d in $cli, $test) { Move-Item -Force "$env:RUNNER_TEMP\\kept$n" "$d\\bin\\node.exe"; $n++ }'],
  ["stale-list", `Copy-Item "$cli\\bin\\hmux.exe" "$env:RUNNER_TEMP\\hmux.kept"\n${signIt('"$cli\\bin\\hmux.exe"').replace("/fd SHA256", "/fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256")}`, "The list of the signed programs is wrong", 'Copy-Item "$env:RUNNER_TEMP\\hmux.kept" "$cli\\bin\\hmux.exe"'],
  ["changed-text", 'Copy-Item "$packed\\resources\\hmux-remote\\README.md" "$env:RUNNER_TEMP\\readme.kept" -ErrorAction SilentlyContinue; Set-Content "$packed\\resources\\hmux-remote\\README.md" more', "Not the resources that were tested", 'if (Test-Path "$env:RUNNER_TEMP\\readme.kept") { Copy-Item "$env:RUNNER_TEMP\\readme.kept" "$packed\\resources\\hmux-remote\\README.md" } else { Remove-Item "$packed\\resources\\hmux-remote\\README.md" }'],
];
for (const [name, before, refusal, after] of tries) {
  if (!pwsh(`${name}-set`, packedAt + before)) continue;
  pwsh(name, again, refusal);
  pwsh(`${name}-back`, packedAt + after);
}
pwsh("check-again", again);
const smoke = spawnSync(process.execPath, ["scripts/qa/windows-desktop-smoke.mjs", "src-tauri/target/release/bundle/nsis"], { encoding: "utf8", maxBuffer: 1 << 28, env: { ...process.env, PUBLISHED_HOST_TOOLS: "true" } });
console.log(`== app: ${smoke.status} ${smoke.status === 0 ? "as expected" : "## NOT AS EXPECTED"}\n${(smoke.stdout + smoke.stderr).slice(-9000)}`);
if (smoke.status !== 0) wrong++;
console.log(wrong ? "## SIGNPACK FAILED" : "SIGNPACK OK");
process.exit(wrong ? 1 : 0);
