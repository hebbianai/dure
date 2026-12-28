; What Tauri's installer doesn't know: Dure's terminals outlive its window.
; Each open terminal is a running hmux-runtime.exe, and Windows neither replaces
; nor deletes the file of a running program. It does rename it, so:
;
; - installing over an open terminal moves the program's old file aside and the
;   terminal goes on;
; - uninstalling says that terminals are open, and then ends them.
;
; Nor does its uninstaller know what an earlier version installed: it deletes the
; files of its own version. NSIS_HOOK_POSTUNINSTALL removes the rest.
;
; Installing and uninstalling close the app first, as Tauri does right after these
; hooks, so nothing opens another terminal meanwhile.
;
; A terminal runs the copy of the program that the app published for its version,
; one folder a version, or, from an earlier app, the one in the install folder.
!define DURE_PUBLISHED "$PROFILE\.local\share\hmux\versions"

Var DureProcesses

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

; The same for every file in the install folder that PATTERN names, and for the
; published programs.
!macro DureProcessesOfEach ACTION PATTERN
  StrCpy $DureProcesses 0
  Push $R8
  Push $R9
  FindFirst $R8 $R9 "$INSTDIR\${PATTERN}"
  ${DoWhile} $R9 != ""
    !insertmacro DureProcessesOf ${ACTION} "$INSTDIR\$R9"
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  FindFirst $R8 $R9 "${DURE_PUBLISHED}\*"
  ${DoWhile} $R9 != ""
    ${If} ${FileExists} "${DURE_PUBLISHED}\$R9\bin\hmux-runtime.exe"
      !insertmacro DureProcessesOf ${ACTION} "${DURE_PUBLISHED}\$R9\bin\hmux-runtime.exe"
    ${EndIf}
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  Pop $R9
  Pop $R8
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  Push $0
  System::Call 'kernel32::GetTickCount() i .r0'
  Rename "$INSTDIR\hmux-runtime.exe" "$INSTDIR\hmux-runtime.old-$0.exe"
  Rename "$INSTDIR\hmux.exe" "$INSTDIR\hmux.old-$0.exe"
  Pop $0
  ; Those that no terminal runs, earlier updates' too. Windows keeps the rest.
  Delete "$INSTDIR\hmux*.old-*.exe"
  ; The command line of the version before. The app takes the only one that is
  ; there, and nothing runs from here: the app installs a copy.
  RMDir /r "$INSTDIR\resources\dure-cli"
  ClearErrors
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ; As in Tauri's uninstaller, /UPDATE keeps what the next version goes on with.
  ${If} $UpdateMode <> 1
    !insertmacro DureProcessesOfEach count "hmux-runtime*.exe"
    ${If} $DureProcesses > 0
    ${AndIf} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON2 \
      "Terminals still open in Dure: $DureProcesses$\r$\n$\r$\nUninstalling Dure ends them and everything running in them." \
      /SD IDOK IDCANCEL`
      ; What Tauri's installer takes for "cancelled".
      SetErrorLevel 1
      Quit
    ${EndIf}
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
  RMDir /r "$INSTDIR\plugins\beads"
  RMDir /r "$INSTDIR\resources\dure-cli"
  RMDir /r "$INSTDIR\resources\hmux-remote"
  RMDir /r "$INSTDIR\resources\mobile-simulator"
  RMDir /r "$INSTDIR\resources\remote-git-checkout-helper"
  Delete "$INSTDIR\resources\install-hmux.sh"
  RMDir "$INSTDIR\plugins"
  RMDir "$INSTDIR\resources"
  RMDir "$INSTDIR"
  ClearErrors
!macroend
