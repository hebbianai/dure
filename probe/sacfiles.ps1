# Which of these does Smart App Control, really on, let through: well-known programs without a signature (is the cloud asked?), Git and Codex's search for Intel, and a copy of an allowed program.
$ErrorActionPreference = "Continue"; $ProgressPreference = "SilentlyContinue"
function Say($text) { Write-Output "## $text" }
$w = Join-Path $env:RUNNER_TEMP "sacfiles"; New-Item -ItemType Directory -Force $w | Out-Null
function Start-It($what, $file, $arguments) {
  if (-not $file -or -not (Test-Path -LiteralPath $file)) { Say "$what : not there"; return }
  $i = New-Object Diagnostics.ProcessStartInfo -Property @{ FileName = $file; Arguments = $arguments; UseShellExecute = $false; RedirectStandardOutput = $true; RedirectStandardError = $true }
  try { $q = [Diagnostics.Process]::Start($i); $o = $q.StandardOutput.ReadToEndAsync(); $e = $q.StandardError.ReadToEndAsync(); if (-not $q.WaitForExit(40000)) { $q.Kill(); Say "$what : not done"; return }
    $t = ("$($o.Result) $($e.Result)" -replace '\s+', ' ').Trim(); Say "$what : ended with $($q.ExitCode), $($t.Substring(0, [math]::Min(120, $t.Length)))"
  } catch { $n = $_.Exception.InnerException; Say "$what : NOT STARTED $($n.NativeErrorCode) $($n.Message)" }
}
$h = @{ "User-Agent" = "probe"; Authorization = "Bearer $env:GH_TOKEN" }
function Asset($repo, $pattern, $tag = "latest") { $r = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/$tag" -Headers $h; $a = $r.assets | Where-Object name -match $pattern | Select-Object -First 1; $f = Join-Path $w $a.name; Invoke-WebRequest $a.browser_download_url -OutFile $f; Say "$repo $($r.tag_name) $($a.name), $($a.download_count) downloads"; $f }
Invoke-WebRequest "https://www.7-zip.org/a/7zr.exe" -OutFile "$w\7zr.exe"
foreach ($p in @("git-for-windows/git", "^MinGit-[\d.]+-64-bit\.zip$", "mingit"), @("BurntSushi/ripgrep", "x86_64-pc-windows-msvc\.zip$", "rg"), @("jqlang/jq", "^jq-windows-amd64\.exe$", "jq"), @("git-for-windows/git", "^PortableGit-[\d.]+-64-bit\.7z\.exe$", "git")) {
  $f = @(Asset $p[0] $p[1]); $f[0..($f.Count - 2)] | Write-Output; $f = $f[-1]
  if ($p[2] -ne "jq") { 7z x $f "-o$w\$($p[2])" -y | Out-Null } else { Copy-Item $f "$w\jq.exe" }
}
cmd /c "npm pack --silent --pack-destination `"$w`" @openai/codex@0.180.0-win32-x64 2>&1" | Out-Host
Get-ChildItem $w -Filter *.tgz | ForEach-Object { 7z x $_.FullName "-o$w\codex" -y | Out-Null; Get-ChildItem "$w\codex" -Filter *.tar | ForEach-Object { 7z x $_.FullName "-o$w\codex" -y | Out-Null } }
function Look {
  Start-It "7zr for Intel" "$w\7zr.exe" "i"
  Start-It "jq for Intel" "$w\jq.exe" "--version"
  Start-It "ripgrep's own build for Intel" ((Get-ChildItem "$w\rg" -Recurse -Filter rg.exe | Select-Object -First 1).FullName) "--version"
  Get-ChildItem "$w\codex" -Recurse -Filter rg.exe -ErrorAction SilentlyContinue | ForEach-Object { Start-It "Codex's rg for Intel" $_.FullName "--version" }
  Start-It "MinGit for Intel" "$w\mingit\mingw64\bin\git.exe" "--version"
  Start-It "MinGit for Intel over https" "$w\mingit\mingw64\bin\git.exe" "ls-remote https://github.com/hebbianai/dure HEAD"
  Start-It "Git for Intel" "$w\git\mingw64\bin\git.exe" "--version"
  Start-It "Git Bash for Intel" "$w\git\usr\bin\bash.exe" "-lc uname"
  Start-It "Git for ARM" "C:\Program Files\Git\clangarm64\bin\git.exe" "--version"
}
Say "--- off"; Look
$since = Get-Date; $key = "HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy"
Set-ItemProperty $key VerifiedAndReputablePolicyState 1 -Type DWord; CiTool.exe -r -json | Out-Null; Start-Sleep 5
Say "--- on: $((Get-ItemProperty $key).VerifiedAndReputablePolicyState)"; Look
Start-Sleep 20; Say "--- once more"; Look
Say "blocked"
Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; Id = 3077; StartTime = $since } -ErrorAction SilentlyContinue | ForEach-Object { $d = @{}; ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $d[$_.Name] = $_.'#text' }; $d['File Name'] -replace '.*\\sacfiles\\', '' } | Group-Object | Sort-Object Count -Descending | ForEach-Object { "   $($_.Count) x $($_.Name)" }
Say "what the cloud said"
Get-WinEvent -FilterHashtable @{ LogName = "Microsoft-Windows-CodeIntegrity/Operational"; Id = 3090, 3091, 3092; StartTime = $since } -ErrorAction SilentlyContinue | ForEach-Object { $d = @{}; ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $d[$_.Name] = $_.'#text' }; "$($_.Id) $(($d.GetEnumerator() | Where-Object { $_.Key -match 'Isg|Smart|Managed|FileName|File Name' } | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' ')" } | Select-Object -First 30
Set-ItemProperty $key VerifiedAndReputablePolicyState 0 -Type DWord; CiTool.exe -r -json | Out-Null
exit 0
