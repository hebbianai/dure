# Smart App Control's own rules, enforced, with the throwaway certificate allowed as a real one is. Then the signed app's whole check.
$ErrorActionPreference = "Continue"; $ProgressPreference = "SilentlyContinue"
function Say($text) { Write-Output "## $text" }
$example = "$env:windir\schemas\CodeIntegrity\ExamplePolicies\SmartAppControl.xml"
Say "rules here: $(Test-Path $example)"; if (-not (Test-Path $example)) { Get-ChildItem (Split-Path $example) | ForEach-Object { "   $($_.Name)" }; exit 0 }
$work = Join-Path $env:RUNNER_TEMP "sacsigned"; New-Item -ItemType Directory -Force $work | Out-Null
[xml]$x = Get-Content $example -Raw
foreach ($r in @($x.SiPolicy.Rules.Rule)) { if ($r.Option -eq "Enabled:Conditional Windows Lockdown Policy") { [void]$x.SiPolicy.Rules.RemoveChild($r) } }
$id = "{$([guid]::NewGuid().ToString().ToUpper())}"; $x.SiPolicy.PolicyID = $id; $x.SiPolicy.BasePolicyID = $id
$file = Join-Path $work "policy.xml"; $x.Save($file)
Add-SignerRule -FilePath $file -CertificatePath (Join-Path $env:RUNNER_TEMP c.cer) -User
Set-RuleOption -FilePath $file -Option 3 -Delete; Set-RuleOption -FilePath $file -Option 16
$bin = Join-Path $work "$id.cip"; ConvertFrom-CIPolicy $file $bin | Out-Null
$since = Get-Date; Say "citool: $((CiTool.exe --update-policy $bin -json) -join ' ')"; Start-Sleep 5
(CiTool.exe -lp -json | ConvertFrom-Json).Policies | Where-Object { $_.PolicyID -eq $id.Trim('{}') } | ForEach-Object { Say "enforced=$($_.IsEnforced)" }
try { $q = [Diagnostics.Process]::Start((New-Object Diagnostics.ProcessStartInfo -Property @{ FileName = "$env:RUNNER_TEMP\programs\hmux.exe"; Arguments = "--version"; UseShellExecute = $false })); $q.WaitForExit(); Say "unsigned hmux.exe: started ## NOT AS EXPECTED" } catch { Say "unsigned hmux.exe: $($_.Exception.InnerException.NativeErrorCode)" }
# What the pass before left on this machine, which is thrown away.
function Clear-Left { foreach ($name in ".dure", ".local\share\hmux", ".local\share\hebbian-ide-cli") { if (Test-Path "$env:USERPROFILE\$name") { Remove-Item -Recurse -Force "$env:USERPROFILE\$name" } } }
Clear-Left
# The check marks hmux-runtime.exe to tell two installations apart, which breaks its signature.
$smoke = Get-Content -Raw scripts/qa/windows-desktop-smoke.mjs
$plain = $smoke -replace '(?m)^.*(appendFileSync\(hostProgram, MARK\)|includes\(MARK\)).*$', ''
if ($plain -eq $smoke) { throw "the check changed" }
Set-Content scripts/qa/windows-desktop-smoke.mjs $plain
$env:PUBLISHED_HOST_TOOLS = "true"
node scripts/qa/windows-desktop-smoke.mjs "src-tauri/target/release/bundle/nsis"
$code = $LASTEXITCODE; Say "app check under the rules ended with $code"
function Start-It($what, $file, $arguments) {
  $i = New-Object Diagnostics.ProcessStartInfo -Property @{ FileName = $file; Arguments = $arguments; UseShellExecute = $false; RedirectStandardOutput = $true; RedirectStandardError = $true }
  try { $q = [Diagnostics.Process]::Start($i); $t = ("$($q.StandardOutput.ReadToEnd()) $($q.StandardError.ReadToEnd())" -replace '\s+', ' ').Trim(); $q.WaitForExit(); Say "$what : ended with $($q.ExitCode), $($t.Substring(0, [math]::Min(150, $t.Length)))"
  } catch { $n = $_.Exception.InnerException; Say "$what : NOT STARTED $($n.NativeErrorCode) $($n.Message)" }
}
$copies = @("$env:LOCALAPPDATA\Dure\hmux-runtime.exe", "$env:LOCALAPPDATA\Dure\hmux.exe") + @(Get-ChildItem "$env:USERPROFILE\.local\share" -Recurse -Filter hmux*.exe -ErrorAction SilentlyContinue | Select-Object -Expand FullName) + @(Get-ChildItem "$env:LOCALAPPDATA\Dure\resources" -Recurse -Filter *.exe | Select-Object -Expand FullName)
foreach ($c in $copies) { $g = Get-AuthenticodeSignature $c; Say "$((Get-FileHash $c).Hash.Substring(0, 12)) $($g.Status) $($g.SignerCertificate.Subject)"; Start-It $c $c "--version" }
Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; StartTime = $since } -ErrorAction SilentlyContinue | Group-Object Id | ForEach-Object { "   event $($_.Name): $($_.Count)" }
Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; StartTime = $since } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match "hmux-runtime|dure" } | Select-Object -First 12 | ForEach-Object { "   $($_.Id) $(($_.Message -replace '\s+', ' ').Substring(0, [math]::Min(330, ($_.Message -replace '\s+', ' ').Length)))" }
Get-ChildItem "$env:USERPROFILE\.local\share" -Recurse -Depth 3 -ErrorAction SilentlyContinue | Select-Object -First 30 | ForEach-Object { "   $($_.FullName)" }
# What the check left running, on a machine that is thrown away.
Get-Process | Where-Object { $_.Path -like "$env:LOCALAPPDATA\Dure\*" -or $_.Path -like "$env:USERPROFILE\.local\share\*" } | Stop-Process -Force; Start-Sleep 3
Clear-Left
Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; Id = 3077; StartTime = $since } -ErrorAction SilentlyContinue | ForEach-Object { $d = @{}; ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $d[$_.Name] = $_.'#text' }; "$($d['File Name']) by $(($d['Process Name'] -split '\\')[-1])" } | Group-Object | Sort-Object Count -Descending | Select-Object -First 50 | ForEach-Object { "   $($_.Count) x $($_.Name)" }
CiTool.exe --remove-policy $id -json | Out-Null
Start-Sleep 5
node scripts/qa/windows-update-smoke.mjs "$env:RUNNER_TEMP/kept-installer" "src-tauri/target/release/bundle/nsis"
Say "update from an unsigned version, without the rules, ended with $LASTEXITCODE"
if ($LASTEXITCODE) { $code = 1 }
exit $code
