# Tauri's signCommand in the job `sign` of windows-release.yml: signs FILE with the
# command that follows it.
param([Parameter(Mandatory)] [string]$File, [Parameter(Mandatory, ValueFromRemainingArguments)] [string[]]$Command)
$ErrorActionPreference = "Stop"
$files = @($File)
# Of the packer's plugins, Tauri signs those that the installer uses. The uninstaller
# uses these two as well.
if ((Split-Path $File -Leaf) -eq "NSISdl.dll") { $files += "nsExec.dll", "LangDLL.dll" | ForEach-Object { Join-Path (Split-Path $File) $_ } }
$program, $arguments = $Command
& $program @arguments @files
exit $LASTEXITCODE
