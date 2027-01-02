$ErrorActionPreference = 'Stop'
$nsis = @('C:\Program Files (x86)\NSIS\makensis.exe') | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $nsis) { choco install nsis -y --no-progress | Out-Null; $nsis = 'C:\Program Files (x86)\NSIS\makensis.exe' }
$w = "$env:RUNNER_TEMP\halfway"; New-Item -ItemType Directory -Force $w | Out-Null
$hooks = (Resolve-Path src-tauri\windows\installer-hooks.nsh).Path
Set-Content "$w\a.nsi" @"
Unicode true
!include LogicLib.nsh
!include FileFunc.nsh
!define MAINBINARYNAME dure
!define PRODUCTNAME Dure
!macro CheckIfAppIsRunning A B
!macroend
Var UpdateMode
Name a
OutFile "$w\a.exe"
RequestExecutionLevel user
!include "$hooks"
Section
  !insertmacro NSIS_HOOK_PREINSTALL
  SetErrorLevel 5
  Quit
SectionEnd
"@
& $nsis /V2 "$w\a.nsi"; if ($LASTEXITCODE) { throw 'makensis' }
$program = (Get-Command node.exe).Source; $size = (Get-Item $program).Length
function Try-It($name, $dir) {
  New-Item -ItemType Directory -Force $dir | Out-Null
  if (-not (Test-Path "$dir\hmux.exe")) { Copy-Item $program "$dir\hmux-runtime.exe"; Set-Content "$dir\hmux.exe" 'the small one' }
  $p = Start-Process "$dir\hmux-runtime.exe" -ArgumentList '-e', '"setTimeout(()=>{},120000)"' -PassThru -WindowStyle Hidden; Start-Sleep 2
  $r = Start-Process "$w\a.exe" -ArgumentList '/S', "/D=$dir" -PassThru -Wait
  $there = (Test-Path "$dir\hmux-runtime.exe") -and (Get-Item "$dir\hmux-runtime.exe").Length -eq $size -and (Test-Path "$dir\hmux.exe")
  $runs = -not $p.HasExited
  $files = (Get-ChildItem $dir -File | ForEach-Object { "$($_.Name) $($_.Length)" }) -join ', '
  Write-Output "## $(if ($there -and $runs -and $r.ExitCode -eq 5) {'ok'} else {'WRONG'}) ${name}: exit $($r.ExitCode), program runs $runs, free $([int]((Get-PSDrive $dir[0]).Free/1MB)) MB, files $files"
  $script:last = $p
}
Try-It 'stopped halfway' "$w\in"
try { [IO.File]::Open("$w\in\hmux-runtime.exe", 'Open', 'ReadWrite', 'None').Close(); Write-Output '## ok the new file can be written over the copy' } catch { Write-Output "## WRONG the copy is in use: $_" }
Try-It 'a second time' "$w\in"
# A disk with room for one of them only.
$vhd = "$w\small.vhdx"; $mb = [int]($size / 1MB) + 30
Set-Content "$w\d.txt" "create vdisk file=`"$vhd`" maximum=$mb type=fixed`nattach vdisk`ncreate partition primary`nformat fs=ntfs quick`nassign letter=Q"
diskpart /s "$w\d.txt" | Out-Null
Start-Sleep 2; Get-PSDrive Q | Out-Null
Try-It 'no room for a copy' 'Q:\in'
