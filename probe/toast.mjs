// Clicks a notification in Windows' panel after its banner went. Throwaway.
import { spawn, spawnSync } from "node:child_process"; import fs from "node:fs"; import path from "node:path";
const out = process.env.PROBE_OUT; fs.mkdirSync(out, { recursive: true });
const pause = (ms) => new Promise((r) => setTimeout(r, ms)); let n = 0;
const say = (what, value = "") => console.log(`## ${what}:`, typeof value === "string" ? value : JSON.stringify(value));
const lib = { powershell: (script) => { const run = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", timeout: 60_000 }); if (run.status !== 0) throw new Error(run.stderr.slice(0, 600)); return run.stdout.trim(); } };
const mouse = `Add-Type -AssemblyName WindowsBase, UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing; Add-Type -Namespace P -Name M -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y); [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, System.UIntPtr e); [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, System.UIntPtr e);'; $null = [P.M]::SetProcessDPIAware(); `;
const screen = (name) => { n += 1; try { lib.powershell(mouse + `$b = [System.Windows.Forms.SystemInformation]::VirtualScreen; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $i.Save('${path.join(out, `${String(n).padStart(2, "0")}-${name}.png`)}')`); } catch (e) { say("screen", e.message.slice(0, 300)); } };
const press = `function Press($x, $y) { $null = [P.M]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 400; [P.M]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80; [P.M]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) }; $S = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; `;
const pressAt = (fromRight, top, fromBottom) => lib.powershell(mouse + press + `Press ($S.Width - ${fromRight}) ${top === null ? `($S.Height - ${fromBottom})` : top}`);
const clock = () => pressAt(70, null, 24);
const colors = (points) => JSON.parse(lib.powershell(mouse + `$S = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $S.Width, $S.Height; $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($S.Location, [System.Drawing.Point]::Empty, $S.Size); ConvertTo-Json -Compress @(${points.map(([right, y]) => `"$($c = $i.GetPixel($S.Width - ${right}, ${y < 0 ? `$S.Height - ${-y}` : y}); $c.R),$($c.G),$($c.B)"`).join(", ")})`)).map((c) => c.split(",").map(Number));
const light = (c) => c.every((part) => part > 215);
const panelOpen = () => colors([[25, 582], [200, 582], [25, 622]]).every(light);
const panel = async (open) => { for (let i = 0; i < 8; i += 1) { if (panelOpen() === open) return true; clock(); for (let k = 0; k < 8; k += 1) { await pause(700); if (panelOpen() === open) { await pause(1200); return true; } } } return false; };
const quiet = () => [[41, 389], [112, 33]][colors([[48, 396], [118, 40]]).findIndex(([r, , b]) => b - r > 60)];
const known = "HKCU:\\Software\\Classes\\AppUserModelId\\";
lib.powershell(`foreach ($a in 'plain','com') { $k = '${known}probe.toast.' + $a; $null = New-Item $k -Force; Set-ItemProperty $k DisplayName ('Probe ' + $a) }; Set-ItemProperty '${known}probe.toast.com' CustomActivator '{6F0D8A52-3B1E-4C57-9A41-7D1F20C4B9E3}'`);
say("panel opens", String(await panel(true))); for (let i = 0; i < 4 && quiet(); i += 1) { pressAt(...quiet()); await pause(1800); } say("quiet", String(Boolean(quiet()))); await panel(false);
const mode = process.argv[3]; const two = mode.includes("two"); const wait = Number(process.argv[4]) * 1000;
if (!mode.includes("reg")) { const made = spawnSync(process.argv[2], [`prepare ${mode}`], { encoding: "utf8", env: { ...process.env, PROBE_ICON: path.join(process.cwd(), "src-tauri", "icons", "icon.ico") } }); say("start menu entry", `${made.status} ${made.stderr}`); if (mode.includes("both")) { const icons = path.join(process.cwd(), "src-tauri", "icons"); const more = mode.includes("empty") ? "" : `; Set-ItemProperty $k DisplayName 'Probe both'` + (mode.includes("png") ? `; Set-ItemProperty $k IconUri '${path.join(icons, "128x128.png")}'` : mode.includes("ico") ? `; Set-ItemProperty $k IconUri '${path.join(icons, "icon.ico")}'` : "");
    lib.powershell(`$k = '${known}probe.toast.link'; $null = New-Item $k -Force${more}`); } await pause(6000); }
const child = spawn(process.argv[2], [mode], { stdio: ["ignore", "pipe", "pipe"] }); let text = ""; child.stdout.on("data", (d) => { text += d; }); child.stderr.on("data", (d) => { text += d; });
await pause(2500); screen("banner");
if (two) { pressAt(250, null, 110); while (!text.includes("shown 2") && child.exitCode === null) await pause(200); }
await pause(wait); say("panel opens", String(await panel(true))); screen("panel"); text += "(clicked now)\n"; pressAt(250, 150); await pause(5000); screen("after"); child.kill();
say(`${mode} after ${wait / 1000} s`, text.replaceAll("\n", " / ").replaceAll("\r", ""));
process.exit(0);
