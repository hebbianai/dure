# What Windows loads as a program in Dure's installer and in the agents' own installs: by content, with who signed it.
# With -Rules also what Smart App Control's own rules say, from the example policy Windows brings (a hosted machine, thrown away).
param([string]$Installer, [switch]$Rules)
$ProgressPreference = "SilentlyContinue"
# Actions sets Stop, and a warning of npm would end the look.
$ErrorActionPreference = "Continue"
function Say($text) { Write-Output "## $text" }
function Magic($path) { try { $s = [IO.File]::OpenRead($path); $b = New-Object byte[] 8; $n = $s.Read($b, 0, 8); $s.Dispose(); if ($n -lt 4) { "" } else { [BitConverter]::ToString($b) } } catch { "" } }
function Programs($root) {
  Get-ChildItem -LiteralPath $root -Recurse -Force -File -ErrorAction SilentlyContinue | Where-Object { $_.LinkType -eq $null -and (Magic $_.FullName).StartsWith("4D-5A") }
}
function Report($what, $root) {
  if (-not (Test-Path -LiteralPath $root)) { Say "$what : not there ($root)"; return }
  $list = @(Programs $root | ForEach-Object { $g = Get-AuthenticodeSignature -LiteralPath $_.FullName
    [pscustomobject]@{ File = $_.FullName.Substring($root.Length); Status = "$($g.Status)"; Signer = ("$($g.SignerCertificate.Subject)" -replace ',.*', ''); MB = [math]::Round($_.Length / 1MB, 1) } })
  Say "$what : $($list.Count) programs, $(@($list | Where-Object Status -ne 'Valid').Count) without a valid signature"
  $list | Group-Object Status, Signer, { [IO.Path]::GetExtension($_.File) } | ForEach-Object { "   $($_.Count) x $($_.Name) e.g. $($_.Group[0].File) $($_.Group[0].MB) MB" }
  $list | Where-Object Status -ne 'Valid' | Select-Object -First 25 | ForEach-Object { "   UNSIGNED $($_.Status) $($_.File) $($_.MB) MB" }
}
$work = Join-Path $env:RUNNER_TEMP "sac"; New-Item -ItemType Directory -Force $work | Out-Null
$setup = (Get-Item "$Installer\*-setup.exe").FullName
Get-CimInstance Win32_OperatingSystem | ForEach-Object { Say "$($_.Caption) $($_.Version) $($_.OSArchitecture)" }
Say "Smart App Control: $((Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -ErrorAction SilentlyContinue).VerifiedAndReputablePolicyState) (0 off, 1 on, 2 evaluation)"
if ($Rules) {
  $example = "$env:windir\schemas\CodeIntegrity\ExamplePolicies\SmartAppControl.xml"
  Say "example policy there: $(Test-Path $example)"
  function Apply($audit) {
    [xml]$x = Get-Content $example -Raw
    foreach ($r in @($x.SiPolicy.Rules.Rule)) { if ($r.Option -eq "Enabled:Conditional Windows Lockdown Policy") { [void]$x.SiPolicy.Rules.RemoveChild($r) } }
    $file = Join-Path $work "policy.xml"; $x.Save($file)
    if ($audit) { Set-RuleOption -FilePath $file -Option 3 } else { Set-RuleOption -FilePath $file -Option 3 -Delete }
    Set-RuleOption -FilePath $file -Option 16
    # The built-in policy's own ID is protected.
    [xml]$z = Get-Content $file -Raw
    $z.SiPolicy.PolicyID = $script:own; $z.SiPolicy.BasePolicyID = $script:own; $z.Save($file)
    [xml]$y = Get-Content $file -Raw
    Say "rules ($(if ($audit) {'audit'} else {'enforced'})): $(@($y.SiPolicy.Rules.Rule).Option -join '; ')"
    $bin = Join-Path $work "$($y.SiPolicy.PolicyID).cip"
    ConvertFrom-CIPolicy $file $bin | Out-Null
    Say "citool: $((CiTool.exe --update-policy $bin -json) -join ' ')"
    (CiTool.exe -lp -json | ConvertFrom-Json).Policies | Where-Object { $_.PolicyID -eq $y.SiPolicy.PolicyID.Trim('{}') } | ForEach-Object { Say "policy $($_.FriendlyName) enforced=$($_.IsEnforced) authorized=$($_.IsAuthorized)" }
  }
  $script:own = "{$([guid]::NewGuid().ToString().ToUpper())}"
  # The real switch, as Microsoft's page for testers sets it.
  $key = "HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy"
  foreach ($state in 1, 2) {
    try { Set-ItemProperty $key VerifiedAndReputablePolicyState $state -Type DWord -ErrorAction Stop; Say "switch set to $state" } catch { Say "switch to $state refused: $($_.Exception.Message)" }
    Say "refresh: $((CiTool.exe -r -json) -join ' ')"
    Say "now: $((Get-ItemProperty $key).VerifiedAndReputablePolicyState)"
    (CiTool.exe -lp -json | ConvertFrom-Json).Policies | Where-Object { $_.FriendlyName -match "Verified" } | ForEach-Object { Say "built-in $($_.FriendlyName) enforced=$($_.IsEnforced) on disk=$($_.IsOnDisk) authorized=$($_.IsAuthorized)" }
    Say "Defender says: $((Get-MpComputerStatus -ErrorAction SilentlyContinue).SmartAppControlState)"
  }
  Set-ItemProperty $key VerifiedAndReputablePolicyState 0 -Type DWord; CiTool.exe -r -json | Out-Null
  appidtel.exe start | Out-Null
  $since = Get-Date
  Apply $true
  Start-Sleep 5
}
# The installer as a person starts it, then what it put there.
$p = Start-Process $setup -ArgumentList "/S" -PassThru -Wait; Say "installer ended with $($p.ExitCode)"
$app = @("$env:LOCALAPPDATA\Dure", "$env:LOCALAPPDATA\Programs\Dure") | Where-Object { Test-Path $_ } | Select-Object -First 1
Report "Dure" $app
# Archives in it, by content.
$arc = @(Get-ChildItem -LiteralPath $app -Recurse -File | Where-Object { (Magic $_.FullName) -match "^(50-4B-03-04|1F-8B|28-B5-2F-FD|FD-37-7A|42-5A-68|37-7A-BC)" })
Say "archives in Dure: $($arc.Count)"
foreach ($a in $arc) { $out = Join-Path $work ("a-" + $a.Name); 7z x $a.FullName "-o$out" -y | Out-Null; Get-ChildItem $out -File -Filter *.tar | ForEach-Object { 7z x $_.FullName "-o$out" -y | Out-Null }; Report "archive $($a.Name)" $out }
# The agents, as Dure's own page installs them.
foreach ($u in "https://claude.ai/install.ps1", "https://chatgpt.com/codex/install.ps1", "https://antigravity.google/cli/install.ps1", "https://code.kimi.com/kimi-code/install.ps1") {
  $j = Start-Job { param($u) $ProgressPreference = "SilentlyContinue"; Invoke-Expression (Invoke-RestMethod $u) } -ArgumentList $u
  if (-not (Wait-Job $j -Timeout 240)) { Stop-Job $j; Say "$u : not done in 4 minutes" } else { Say "$u : $($j.State)" }
}
Report "Claude Code" "$env:USERPROFILE\.local\bin"
Report "Codex" "$env:LOCALAPPDATA\Programs\OpenAI"
Report "Codex in .codex" "$env:USERPROFILE\.codex"
Report "Antigravity" "$env:LOCALAPPDATA\agy"
Report "Kimi" "$env:USERPROFILE\.kimi-code"
foreach ($n in "@openai/codex", "@anthropic-ai/claude-code", "@google/gemini-cli", "@qwen-code/qwen-code", "@earendil-works/pi-coding-agent") {
  $to = Join-Path $work ("npm-" + ($n -replace '[@/]', '_')); cmd /c "npm install --global --prefix `"$to`" $n --no-audit --no-fund 2>&1" | Select-Object -Last 1
  Report "npm $n" $to
}
Report "Node" (Split-Path (Get-Command node.exe).Source)
Say "starts"
$starts = @(Get-ChildItem $app -Recurse -Filter node.exe | Select-Object -First 1 -Expand FullName) + "$app\hmux.exe" + "$env:USERPROFILE\.local\bin\claude.exe" + @(Get-ChildItem "$env:LOCALAPPDATA\Programs\OpenAI", "$work\npm-_openai_codex" -Recurse -Filter codex.exe -ErrorAction SilentlyContinue | Select-Object -Expand FullName)
foreach ($s in $starts) { if ($s -and (Test-Path $s)) { Say "$s --version: $((& $s --version 2>&1 | Select-Object -First 1))" } }
# Native modules are loaded, not started.
foreach ($m in @(Get-ChildItem $app, $work, "$env:USERPROFILE\.codex" -Recurse -Filter *.node -ErrorAction SilentlyContinue | Where-Object { $_.FullName -match "x64|arm64|Release" } | Select-Object -First 12)) { Say "load $($m.Name): $((node -e 'try { process.dlopen({exports:{}}, process.argv[1]); console.log(`ok`) } catch (e) { console.log(e.message.slice(0, 160)) }' $m.FullName))" }
if ($Rules) {
  function Events($id, $since) {
    Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; Id = $id; StartTime = $since } -ErrorAction SilentlyContinue | ForEach-Object {
      $d = @{}; ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $d[$_.Name] = $_.'#text' }
      "$($d['File Name'] -replace '.*\\(Users|hostedtoolcache|Windows|Program Files[^\\]*)\\', '$1\') by $(($d['Process Name'] -split '\\')[-1])" } | Group-Object | Sort-Object Count -Descending | Select-Object -First 60 | ForEach-Object { "   $($_.Count) x $($_.Name)" }
  }
  Start-Sleep 3
  Say "would be blocked (3076)"; Events 3076 $since
  # What a program that starts a blocked one is told.
  $mid = Get-Date
  $unsigned = "$app\hmux.exe"; $copy = Join-Path $work "never-started.exe"; Copy-Item "$app\hmux-runtime.exe" $copy; Add-Content $copy "x"
  Apply $false
  Start-Sleep 5
  foreach ($s in $unsigned, $copy) {
    Say "enforced, cmd: $((cmd /c "`"$s`" --version" 2>&1 | Out-String).Trim())"
    Say "enforced, node: $((node -e 'const r = require(`child_process`).spawnSync(process.argv[1], [`--version`]); console.log(JSON.stringify({ status: r.status, code: r.error && r.error.code, errno: r.error && r.error.errno, out: String(r.stdout || ``).slice(0, 60) }))' $s 2>&1))"
    try { $q = [Diagnostics.Process]::Start((New-Object Diagnostics.ProcessStartInfo -Property @{ FileName = $s; Arguments = "--version"; UseShellExecute = $false })); $q.WaitForExit(); Say "enforced, .NET: started, $($q.ExitCode)" } catch { Say "enforced, .NET: $($_.Exception.InnerException.NativeErrorCode) $($_.Exception.InnerException.Message)" }
  }
  Say "blocked (3077)"; Events 3077 $mid
}
exit 0
