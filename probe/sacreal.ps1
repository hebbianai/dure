# A hosted Windows 11 machine, thrown away afterwards, with Smart App Control on.
# switch: the real one, and what a person's tools do under it. app: the same rules enforced, Dure's own files allowed as a signature would, and the app's whole check.
param([string]$Part, [string]$Installer)
$ErrorActionPreference = "Continue"; $ProgressPreference = "SilentlyContinue"
function Say($text) { Write-Output "## $text" }
$work = Join-Path $env:RUNNER_TEMP "sacreal"; New-Item -ItemType Directory -Force $work | Out-Null
$setup = (Get-Item "$Installer\*-setup.exe").FullName
function Blocked($since) {
  Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; Id = 3077; StartTime = $since } -ErrorAction SilentlyContinue | ForEach-Object {
    $d = @{}; ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $d[$_.Name] = $_.'#text' }
    "$($d['File Name']) by $(($d['Process Name'] -split '\\')[-1])" } | Group-Object | Sort-Object Count -Descending | Select-Object -First 70 | ForEach-Object { "   $($_.Count) x $($_.Name)" }
}
function Start-It($what, $file, $arguments) {
  if (-not $file -or -not (Test-Path -LiteralPath $file)) { Say "$what : not there"; return }
  $i = New-Object Diagnostics.ProcessStartInfo -Property @{ FileName = $file; Arguments = $arguments; UseShellExecute = $false; RedirectStandardOutput = $true; RedirectStandardError = $true }
  try { $q = [Diagnostics.Process]::Start($i); $o = $q.StandardOutput.ReadToEndAsync(); $e = $q.StandardError.ReadToEndAsync(); if (-not $q.WaitForExit(60000)) { $q.Kill(); Say "$what : not done in a minute"; return }
    Say "$what : ended with $($q.ExitCode), $((("$($o.Result) $($e.Result)") -replace '\s+', ' ').Trim() | ForEach-Object { $_.Substring(0, [math]::Min(170, $_.Length)) })"
  } catch { $n = $_.Exception.InnerException; Say "$what : NOT STARTED $($n.NativeErrorCode) $($n.Message)" }
}
if ($Part -eq "switch") {
  foreach ($u in "https://claude.ai/install.ps1", "https://chatgpt.com/codex/install.ps1") { $j = Start-Job { param($u) $ProgressPreference = "SilentlyContinue"; Invoke-Expression (Invoke-RestMethod $u) } -ArgumentList $u; Wait-Job $j -Timeout 200 | Out-Null; Say "$u : $($j.State)" }
  foreach ($n in "@openai/codex", "@anthropic-ai/claude-code", "@google/gemini-cli", "@qwen-code/qwen-code", "@earendil-works/pi-coding-agent") { $to = Join-Path $work ("npm-" + ($n -replace '[@/]', '_')); cmd /c "npm install --global --prefix `"$to`" $n --no-audit --no-fund 2>&1" | Select-Object -Last 1 }
  $node = (Get-Command node.exe).Source
  function Look {
    Start-It "git" "C:\Program Files\Git\cmd\git.exe" "--version"
    Start-It "git over https" "C:\Program Files\Git\cmd\git.exe" "ls-remote https://github.com/hebbianai/dure HEAD"
    Start-It "Git Bash" "C:\Program Files\Git\bin\bash.exe" "-lc `"uname; ls / | head -2`""
    Start-It "node" $node "--version"
    Start-It "Claude" "$env:USERPROFILE\.local\bin\claude.exe" "--version"
    Get-ChildItem "$env:USERPROFILE\.codex\packages", "$work\npm-_openai_codex" -Recurse -Filter *.exe -ErrorAction SilentlyContinue | Where-Object { $_.Name -in "codex.exe", "rg.exe" } | ForEach-Object { Start-It "Codex's $($_.Name)" $_.FullName "--version" }
    foreach ($m in "gemini", "qwen", "pi", "codex", "claude") { Get-ChildItem $work -Recurse -Depth 1 -Filter "$m.cmd" | Select-Object -First 1 | ForEach-Object { Start-It "npm's $m" "$env:SystemRoot\System32\cmd.exe" "/d /c `"$($_.FullName)`" --version" } }
    Get-ChildItem $work -Recurse -Filter *.node | Where-Object { $_.FullName -match "win32-arm64|Release" } | ForEach-Object { Start-It "module $($_.Name) of $(($_.FullName.Substring($work.Length) -split '\\')[1])" $node "-e `"try{process.dlopen({exports:{}},process.argv[1]);console.log('loaded')}catch(e){console.log(e.code+' '+e.message.slice(0,140))}`" `"$($_.FullName)`"" }
    Start-It "Dure's installer, unsigned" $setup "/S"
  }
  Say "--- off"; Look
  Start-Process "$env:LOCALAPPDATA\Dure\uninstall.exe" -ArgumentList "/S" -Wait -ErrorAction SilentlyContinue
  $since = Get-Date; $key = "HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy"
  Set-ItemProperty $key VerifiedAndReputablePolicyState 1 -Type DWord; CiTool.exe -r -json | Out-Null; Start-Sleep 5
  (CiTool.exe -lp -json | ConvertFrom-Json).Policies | Where-Object { $_.FriendlyName -eq "VerifiedAndReputableDesktop" } | ForEach-Object { Say "--- on: enforced=$($_.IsEnforced), PowerShell $($ExecutionContext.SessionState.LanguageMode)" }
  Look
  Say "blocked"; Blocked $since
  Set-ItemProperty $key VerifiedAndReputablePolicyState 0 -Type DWord; CiTool.exe -r -json | Out-Null
  exit 0
}
# What the signature would allow: everything in the installer, by its hash.
$mine = Join-Path $work "mine"; 7z x $setup "-o$mine" -y | Out-Null; Copy-Item $setup $mine
$hashes = Join-Path $work "hashes.xml"; New-CIPolicy -ScanPath $mine -Level Hash -UserPEs -FilePath $hashes -MultiplePolicyFormat 3>$null | Out-Null
$base = Join-Path $work "base.xml"; [xml]$x = Get-Content "$env:windir\schemas\CodeIntegrity\ExamplePolicies\SmartAppControl.xml" -Raw
foreach ($r in @($x.SiPolicy.Rules.Rule)) { if ($r.Option -eq "Enabled:Conditional Windows Lockdown Policy") { [void]$x.SiPolicy.Rules.RemoveChild($r) } }
$id = "{$([guid]::NewGuid().ToString().ToUpper())}"; $x.SiPolicy.PolicyID = $id; $x.SiPolicy.BasePolicyID = $id; $x.Save($base)
$file = Join-Path $work "policy.xml"; Merge-CIPolicy -PolicyPaths $base, $hashes -OutputFilePath $file | Out-Null
Set-RuleOption -FilePath $file -Option 3 -Delete; Set-RuleOption -FilePath $file -Option 16
[xml]$y = Get-Content $file -Raw; $y.SiPolicy.PolicyID = $id; $y.SiPolicy.BasePolicyID = $id; $y.Save($file)
Say "hash rules: $(@($y.SiPolicy.FileRules.Allow).Count); options: $(@($y.SiPolicy.Rules.Rule).Option -join '; ')"
$bin = Join-Path $work "$id.cip"; ConvertFrom-CIPolicy $file $bin | Out-Null
$since = Get-Date
Say "citool: $((CiTool.exe --update-policy $bin -json) -join ' ')"; Start-Sleep 5
(CiTool.exe -lp -json | ConvertFrom-Json).Policies | Where-Object { $_.PolicyID -eq $id.Trim('{}') } | ForEach-Object { Say "enforced=$($_.IsEnforced)" }
$copy = Join-Path $work "other.exe"; Copy-Item "$mine\hmux.exe" $copy; Add-Content $copy "x"; Start-It "a changed copy of hmux.exe" $copy "--version"
Start-It "hmux.exe itself" "$mine\hmux.exe" "--version"
node scripts/qa/windows-desktop-smoke.mjs $Installer
$code = $LASTEXITCODE; Say "app check ended with $code"
# Why a copy of an allowed program is or isn't.
$source = "$env:LOCALAPPDATA\Dure\hmux-runtime.exe"; if (-not (Test-Path $source)) { $source = "$mine\hmux-runtime.exe" }
$published = @(Get-ChildItem "$env:USERPROFILE\.local\share\hmux\versions" -Recurse -Filter hmux-runtime.exe -ErrorAction SilentlyContinue | Select-Object -Expand FullName)
$again = Join-Path $work "again\hmux-runtime.exe"; New-Item -ItemType Directory -Force (Split-Path $again) | Out-Null; Copy-Item $source $again
foreach ($f in @($source, $again) + $published) { Say "$((Get-FileHash $f).Hash.Substring(0, 16)) $((Get-Item $f).Length) $f"; Start-It "  started" $f "build-info" }
foreach ($f in $published) { Say "attributes: $((fsutil file queryEA $f) -join ' ' | ForEach-Object { $_.Substring(0, [math]::Min(400, $_.Length)) })" }
Say "rules for it: $(@($y.SiPolicy.FileRules.Allow | Where-Object { $_.FriendlyName -match 'hmux-runtime' } | ForEach-Object { $_.FriendlyName + ' ' + $_.Hash.Substring(0, 16) }) -join '; ')"
Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; Id = 3077; StartTime = $since } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match "hmux-runtime" } | Select-Object -First 2 | ForEach-Object { ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { "   $($_.Name) = $($_.'#text')" } }
Say "blocked"; Blocked $since
exit $code
