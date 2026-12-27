; What Tauri's installer doesn't know: Dure's terminals outlive its window.
; Each open terminal is a running hmux-runtime.exe, and Windows neither replaces
; nor deletes the file of a running program. It does rename it, so:
;
; - installing over an open terminal moves the program's old file aside and the
;   terminal goes on;
; - uninstalling says that terminals are open, and then ends them.

Var DureOpenTerminals

; Does ACTION, "count" or "end", with every process that runs FILE.
; Counting adds to $DureOpenTerminals.
!macro DureProcessesOf ACTION FILE
  System::Store S
  System::Call 'rstrtmgr::RmStartSession(*i .r0, i 0, w .r1) i .r2'
  ${If} $2 = 0
    System::Call '*(w "${FILE}") p .r3'
    System::Call 'rstrtmgr::RmRegisterResources(i r0, i 1, p r3, i 0, p 0, i 0, p 0)'
    System::Free $3
    System::Call 'rstrtmgr::RmGetList(i r0, *i .r4, *i 0, p 0, *i .r5) i .r2'
    ${If} $2 = ${ERROR_MORE_DATA}
      !if "${ACTION}" == "count"
        IntOp $DureOpenTerminals $DureOpenTerminals + $4
      !else
        ; An RM_PROCESS_INFO is 668 bytes and begins with the process ID.
        IntOp $6 $4 * 668
        System::Alloc $6
        Pop $6
        System::Call 'rstrtmgr::RmGetList(i r0, *i .r5, *i r4r4, p r6, *i .r7) i .r2'
        ${If} $2 = 0
          StrCpy $7 $6
          ${DoWhile} $4 > 0
            System::Call '*$7(i .r8)'
            ; PROCESS_TERMINATE | SYNCHRONIZE
            System::Call 'kernel32::OpenProcess(i 0x100001, i 0, i r8) p .r9'
            ${If} $9 P<> 0
              System::Call 'kernel32::TerminateProcess(p r9, i 1)'
              System::Call 'kernel32::WaitForSingleObject(p r9, i 5000)'
              System::Call 'kernel32::CloseHandle(p r9)'
            ${EndIf}
            IntOp $7 $7 + 668
            IntOp $4 $4 - 1
          ${Loop}
        ${EndIf}
        System::Free $6
      !endif
    ${EndIf}
    System::Call 'rstrtmgr::RmEndSession(i r0)'
  ${EndIf}
  System::Store L
!macroend

; The same for every file in the install folder that PATTERN names.
!macro DureProcessesOfEach ACTION PATTERN
  Push $R8
  Push $R9
  FindFirst $R8 $R9 "$INSTDIR\${PATTERN}"
  ${DoWhile} $R9 != ""
    !insertmacro DureProcessesOf ${ACTION} "$INSTDIR\$R9"
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
  Pop $R9
  Pop $R8
!macroend

; Moves NAME.exe aside when it runs. A copy takes its place, because the person
; can still cancel the installation after this.
!macro DureMoveAside NAME
  ${If} ${FileExists} "$INSTDIR\${NAME}.exe"
    Push $0
    ClearErrors
    FileOpen $0 "$INSTDIR\${NAME}.exe" a
    ${If} ${Errors}
      System::Call 'kernel32::GetTickCount() i .r0'
      ClearErrors
      Rename "$INSTDIR\${NAME}.exe" "$INSTDIR\${NAME}.old-$0.exe"
      ${IfNot} ${Errors}
        CopyFiles /SILENT "$INSTDIR\${NAME}.old-$0.exe" "$INSTDIR\${NAME}.exe"
      ${EndIf}
    ${Else}
      FileClose $0
    ${EndIf}
    ClearErrors
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; Those of earlier updates whose terminals have ended; Windows keeps the rest.
  Delete "$INSTDIR\hmux*.old-*.exe"
  !insertmacro DureMoveAside "hmux-runtime"
  !insertmacro DureMoveAside "hmux"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; An installer can run the old version's uninstaller first, with /UPDATE.
  ${If} $UpdateMode <> 1
    StrCpy $DureOpenTerminals 0
    !insertmacro DureProcessesOfEach count "hmux-runtime*.exe"
    ${If} $DureOpenTerminals > 0
    ${AndIf} $PassiveMode <> 1
    ${AndIf} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON2 \
      "Terminals still open in Dure: $DureOpenTerminals$\r$\n$\r$\nUninstalling Dure ends them and everything running in them." \
      /SD IDOK IDCANCEL`
      SetErrorLevel 1
      Quit
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; The app is closed by now, so nothing opens another terminal.
  ${If} $UpdateMode <> 1
    !insertmacro DureProcessesOfEach end "hmux*.exe"
    Delete "$INSTDIR\hmux*.exe"
    RMDir "$INSTDIR"
  ${EndIf}
!macroend
