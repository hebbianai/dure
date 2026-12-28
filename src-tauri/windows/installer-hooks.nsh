; What Tauri's installer doesn't know: Dure's terminals outlive its window.
; Each open terminal is a running hmux-runtime.exe, and Windows neither replaces
; nor deletes the file of a running program. It does rename it, so:
;
; - installing over an open terminal moves the program's old file aside and the
;   terminal goes on;
; - uninstalling says that terminals and agents are open, and then ends them.
;
; What the app put outside its folder, Dure's own command takes away: the backend,
; the command line, and Dure's entries in the settings of Claude and others
; (cli/lib/backend-leave-here.mjs).
;
; Nor does its uninstaller know what an earlier version installed: it deletes the
; files of its own version. NSIS_HOOK_POSTUNINSTALL removes the rest.
;
; Installing and uninstalling close the app first, as Tauri does right after these
; hooks, so nothing opens another terminal meanwhile.
;
; A terminal runs the copy of the program that the app published for its version,
; one folder a version, or, from an earlier app, the one in the install folder. An
; agent that the backend started runs the one in the backend's own release.
!define DURE_PUBLISHED "$PROFILE\.local\share\hmux\versions"
!define DURE_RELEASES "$PROFILE\.local\share\hebbian-ide-cli"

Var DureProcesses

; Runs `dure backend leave-here` from the app's own copy, without a window. What it
; can't do, it says in the uninstaller's details. It doesn't stop the uninstaller.
!macro DureLeaves
  Push $R8
  Push $R9
  FindFirst $R8 $R9 "$INSTDIR\resources\dure-cli\versions\*"
  ${DoWhile} $R9 != ""
    ${If} ${FileExists} "$INSTDIR\resources\dure-cli\versions\$R9\bin\dure.mjs"
      nsExec::ExecToLog /TIMEOUT=120000 '"$INSTDIR\resources\dure-cli\versions\$R9\bin\node.exe" "$INSTDIR\resources\dure-cli\versions\$R9\bin\dure.mjs" backend leave-here'
      Pop $R9
      ${Break}
    ${EndIf}
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  Pop $R9
  Pop $R8
!macroend

; Does ACTION, "count" or "end", with each process whose program is FILE, and
; adds their number to $DureProcesses. The Restart Manager also names processes
; that only have the file open; their own programs have other names, and they are
; left alone.
!macro DureProcessesOf ACTION FILE
  System::Store S
  System::Call 'rstrtmgr::RmStartSession(*i .r0, i 0, w .r1) i .r2'
  ${If} $2 = 0
    System::Call '*(w "${FILE}") p .r3'
    System::Call 'rstrtmgr::RmRegisterResources(i r0, i 1, p r3, i 0, p 0, i 0, p 0)'
    System::Free $3
    System::Call 'rstrtmgr::RmGetList(i r0, *i .r4, *i 0, p 0, *i .r5) i .r2'
    ${If} $2 = ${ERROR_MORE_DATA}
      ; Room for some that start before the second call. An RM_PROCESS_INFO is
      ; 668 bytes and begins with the process ID.
      IntOp $4 $4 + 8
      IntOp $6 $4 * 668
      System::Alloc $6
      Pop $6
      System::Call 'rstrtmgr::RmGetList(i r0, *i .r5, *i r4r4, p r6, *i .r7) i .r2'
      ${If} $2 = 0
        StrCpy $7 $6
        ${DoWhile} $4 > 0
          System::Call '*$7(i .r8)'
          ; PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE
          System::Call 'kernel32::OpenProcess(i 0x101001, i 0, i r8) p .r9'
          ${If} $9 P<> 0
            StrCpy $R0 ""
            System::Call 'kernel32::QueryFullProcessImageNameW(p r9, i 0, w .R0, *i ${NSIS_MAX_STRLEN})'
            ${GetFileName} "$R0" $R0
            StrCpy $R0 $R0 4
            ${If} $R0 == "hmux"
              IntOp $DureProcesses $DureProcesses + 1
              !if "${ACTION}" == "end"
                System::Call 'kernel32::TerminateProcess(p r9, i 1)'
                System::Call 'kernel32::WaitForSingleObject(p r9, i 5000)'
              !endif
            ${EndIf}
            System::Call 'kernel32::CloseHandle(p r9)'
          ${EndIf}
          IntOp $7 $7 + 668
          IntOp $4 $4 - 1
        ${Loop}
      ${EndIf}
      System::Free $6
    ${EndIf}
    System::Call 'rstrtmgr::RmEndSession(i r0)'
  ${EndIf}
  System::Store L
!macroend

; Whether FOLDER holds nothing or isn't there: OTHERS stays as it is, or is 1.
!macro DureLookFor FOLDER OTHERS
  Push $R8
  Push $R9
  FindFirst $R8 $R9 "${FOLDER}\*"
  ${DoWhile} $R9 != ""
    ${If} $R9 != "."
    ${AndIf} $R9 != ".."
      StrCpy ${OTHERS} 1
    ${EndIf}
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  Pop $R9
  Pop $R8
!macroend

; ACTION for the terminals' programs in each version in FOLDER.
!macro DureProcessesOfVersions ACTION FOLDER
  FindFirst $R8 $R9 "${FOLDER}\*"
  ${DoWhile} $R9 != ""
    ${If} ${FileExists} "${FOLDER}\$R9\bin\hmux-runtime.exe"
      !insertmacro DureProcessesOf ${ACTION} "${FOLDER}\$R9\bin\hmux-runtime.exe"
    ${EndIf}
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
!macroend

; The same as DureProcessesOf for every file in the install folder that PATTERN
; names, and for the versions outside it. Dure's own command has ended those
; already, unless it couldn't run.
!macro DureProcessesOfEach ACTION PATTERN
  StrCpy $DureProcesses 0
  Push $R7
  Push $R8
  Push $R9
  FindFirst $R8 $R9 "$INSTDIR\${PATTERN}"
  ${DoWhile} $R9 != ""
    !insertmacro DureProcessesOf ${ACTION} "$INSTDIR\$R9"
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  !insertmacro DureProcessesOfVersions ${ACTION} "${DURE_RELEASES}\versions"
  ; A development build shares the others, and then they stay (whatGoes in
  ; cli/lib/backend-leave-here.mjs).
  StrCpy $R7 0
  !insertmacro DureLookFor "${DURE_RELEASES}\channels" $R7
  !insertmacro DureLookFor "$PROFILE\.dure\channels" $R7
  ${If} $R7 = 0
    !insertmacro DureProcessesOfVersions ${ACTION} "${DURE_PUBLISHED}"
  ${EndIf}
  Pop $R9
  Pop $R8
  Pop $R7
!macroend

; Moves a program that may be running out of the new file's way and leaves a copy
; under its name, so that Dure is whole if the installation stops halfway. TICKS
; makes the name its own.
!macro DureSetAside NAME TICKS
  Push $1
  ${If} ${FileExists} "$INSTDIR\${NAME}.exe"
    ClearErrors
    Rename "$INSTDIR\${NAME}.exe" "$INSTDIR\${NAME}.old-${TICKS}.exe"
    ${IfNot} ${Errors}
      System::Call 'kernel32::CopyFileW(w "$INSTDIR\${NAME}.old-${TICKS}.exe", w "$INSTDIR\${NAME}.exe", i 0) i .r1'
      ${If} $1 = 0
        Delete "$INSTDIR\${NAME}.exe"
        Rename "$INSTDIR\${NAME}.old-${TICKS}.exe" "$INSTDIR\${NAME}.exe"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $1
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  Push $0
  System::Call 'kernel32::GetTickCount() i .r0'
  !insertmacro DureSetAside "hmux-runtime" $0
  !insertmacro DureSetAside "hmux" $0
  Pop $0
  ; Those that no terminal runs, earlier updates' too. Windows keeps the rest.
  Delete "$INSTDIR\hmux*.old-*.exe"
  ; The command line of the version before. The app takes the only one that is
  ; there, and nothing runs from here: the app installs a copy.
  RMDir /r "$INSTDIR\resources\dure-cli"
  ClearErrors
!macroend

; Windows tells a running program of a click on its notification in the
; notification centre only when the program is registered here. The name on the
; Start menu entry alone gets it only clicks on the banner (#4885). With this
; entry it takes the name and the picture from here, both or none.
!define DURE_NOTIFIES "Software\Classes\AppUserModelId\${BUNDLEID}"

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr SHCTX "${DURE_NOTIFIES}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr SHCTX "${DURE_NOTIFIES}" "IconUri" "$INSTDIR\resources\icon.png"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ; As in Tauri's uninstaller, /UPDATE keeps what the next version goes on with.
  ${If} $UpdateMode <> 1
    !insertmacro DureProcessesOfEach count "hmux-runtime*.exe"
    ${If} $DureProcesses > 0
    ${AndIf} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON2 \
      "Terminals and agents still open in Dure: $DureProcesses$\r$\n$\r$\nUninstalling Dure ends them and everything running in them." \
      /SD IDOK IDCANCEL`
      ; What Tauri's installer takes for "cancelled".
      SetErrorLevel 1
      Quit
    ${EndIf}
    !insertmacro DureLeaves
    !insertmacro DureProcessesOfEach end "hmux*.exe"
    ; Windows can hold the file of a program that has just ended a little longer.
    Push $0
    ${For} $0 1 50
      ; hmux.exe last, so that Dure stays whole when a terminal's program stays.
      Delete "$INSTDIR\hmux-runtime*.exe"
      ${IfNot} ${FileExists} "$INSTDIR\hmux-runtime*.exe"
        Delete "$INSTDIR\hmux*.exe"
        ${IfNot} ${FileExists} "$INSTDIR\hmux*.exe"
          ${Break}
        ${EndIf}
      ${EndIf}
      Sleep 100
    ${Next}
    ClearErrors
    Pop $0
    ${If} ${FileExists} "$INSTDIR\hmux*.exe"
      ; The app and its uninstaller are still there, so the person can try again.
      MessageBox MB_OK|MB_ICONSTOP \
        "Dure is not uninstalled: a terminal or another program still uses its files.$\r$\n$\r$\nClose it and try again. If Dure ran as administrator, uninstall it as administrator." \
        /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
  ${EndIf}
!macroend

; Everything any version put beside the programs. An update leaves the files that
; the new version no longer ships, so A LINE STAYS HERE WHEN ITS RESOURCE IS
; RETIRED: somebody may have updated from a version that had it. A test fails when
; a resource of tauri.conf.json or tauri.windows.conf.json has no line
; (scripts/windows-desktop-contract.test.mjs).
;
; /r only for a folder that nobody but Dure writes to. The person can install into
; a folder with things of their own, so "resources", "plugins" and the install
; folder go only when they are empty.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey SHCTX "${DURE_NOTIFIES}"
  RMDir /r "$INSTDIR\plugins\beads"
  RMDir /r "$INSTDIR\resources\dure-cli"
  RMDir /r "$INSTDIR\resources\hmux-remote"
  RMDir /r "$INSTDIR\resources\mobile-simulator"
  RMDir /r "$INSTDIR\resources\remote-git-checkout-helper"
  Delete "$INSTDIR\resources\icon.png"
  Delete "$INSTDIR\resources\install-hmux.sh"
  RMDir "$INSTDIR\plugins"
  RMDir "$INSTDIR\resources"
  RMDir "$INSTDIR"
  ClearErrors
!macroend
