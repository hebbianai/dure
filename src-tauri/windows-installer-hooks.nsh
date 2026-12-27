; Dure's additions to Tauri's NSIS installer (bundle.windows.nsis.installerHooks).
;
; A terminal session keeps its hmux programs running while Dure is closed for
; an update, and the hook of a question Claude asked may wait in one for a day
; (#2359). Windows does not let the installer write over a running program, but
; does let it be renamed. So a program in use is set aside under another name,
; where it runs on, and the update neither fails nor waits for it. The next
; installation, or the uninstaller, deletes it once nothing runs it.

; Every program Dure bundles beside its own (bundle.externalBin).
!macro DURE_FOR_EACH_SESSION_PROGRAM ACTION
  !insertmacro ${ACTION} "hmux-runtime.exe"
  !insertmacro ${ACTION} "hmux.exe"
!macroend

; One that still runs stays. That is no error of the installation.
!macro DURE_DELETE_SET_ASIDE PROGRAM
  Delete "$INSTDIR\${PROGRAM}.dure-old-*"
  ClearErrors
!macroend

!macro DURE_SET_ASIDE_IF_IN_USE PROGRAM
  ${If} ${FileExists} "$INSTDIR\${PROGRAM}"
    ClearErrors
    FileOpen $R8 "$INSTDIR\${PROGRAM}" a
    ${IfNot} ${Errors}
      FileClose $R8
    ${Else}
      StrCpy $R8 1
      ${While} ${FileExists} "$INSTDIR\${PROGRAM}.dure-old-$R8"
        IntOp $R8 $R8 + 1
      ${EndWhile}
      ClearErrors
      Rename "$INSTDIR\${PROGRAM}" "$INSTDIR\${PROGRAM}.dure-old-$R8"
      ${IfNot} ${Errors}
        ; The person can still cancel. What was installed then works as before.
        CopyFiles /SILENT "$INSTDIR\${PROGRAM}.dure-old-$R8" "$INSTDIR\${PROGRAM}"
        ${If} ${Errors}
          ; No room for the copy, say: put the program itself back.
          ClearErrors
          Delete "$INSTDIR\${PROGRAM}"
          Rename "$INSTDIR\${PROGRAM}.dure-old-$R8" "$INSTDIR\${PROGRAM}"
        ${EndIf}
      ${EndIf}
    ${EndIf}
    ClearErrors
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $R8
  !insertmacro DURE_FOR_EACH_SESSION_PROGRAM DURE_DELETE_SET_ASIDE
  !insertmacro DURE_FOR_EACH_SESSION_PROGRAM DURE_SET_ASIDE_IF_IN_USE
  Pop $R8
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro DURE_FOR_EACH_SESSION_PROGRAM DURE_DELETE_SET_ASIDE
!macroend
