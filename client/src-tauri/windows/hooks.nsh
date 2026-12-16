; LingKong Desktop, per-user installer. Only these four bundled files are
; replaced. Settings, devices, recordings and authentication data are external.
!include "LogicLib.nsh"

Var LkLock
Var LkRestore
Var LkOldVersion

!macro LkPrograms Action
  !insertmacro ${Action} "lingkong.exe"
  !insertmacro ${Action} "lingkong-mcp.exe"
  !insertmacro ${Action} "lingkong-cli.exe"
  !insertmacro ${Action} "WebView2Loader.dll"
!macroend

!macro LkUnlock
  ${If} $LkLock != ""
  ${AndIf} $LkLock != -1
    System::Call 'kernel32::CloseHandle(p $LkLock)'
    StrCpy $LkLock ""
  ${EndIf}
!macroend

!macro LkProbe File
  ${If} ${FileExists} "$INSTDIR\${File}"
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${File}") i.r0'
    IntOp $0 $0 & 0x410
    ${If} $0 != 0
      Abort "The destination contains an unexpected directory or link."
    ${EndIf}
    ; Probe an existing file without truncating it. A mapped image cannot
    ; be opened for exclusive write until its process has exited.
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${File}", i 0x40000000, i 0, p 0, i 3, i 0x80, p 0) p.r0'
    ${If} $0 == -1
      Goto lk_retry
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
    IntOp $2 $2 + 1
  ${EndIf}
!macroend

!macro LkLockPrograms
  ; CREATE_NEW, FILE_FLAG_DELETE_ON_CLOSE. A failed/crashed installer leaves
  ; no persistent lock. Sidecars only honor the lock next to their own EXE.
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\.lingkong-update.lock", i 0x80000000, i 0, p 0, i 1, i 0x04000100, p 0) p.r0'
  StrCpy $LkLock $0
  ${If} $LkLock == -1
    Abort "An installation is already running, or the destination is not writable."
  ${EndIf}
  StrCpy $1 60
  lk_wait:
    StrCpy $2 0
    !insertmacro LkPrograms LkProbe
    ; Tauri's next check would terminate any same-named app in passive mode.
    ; Defer instead if an instance is still exiting or running elsewhere.
    nsis_tauri_utils::FindProcessCurrentUser "${MAINBINARYNAME}.exe"
    Pop $0
    ${If} $0 != 0
      Goto lk_ready
    ${EndIf}
  lk_retry:
    IntOp $1 $1 - 1
    ${If} $1 <= 0
      !insertmacro LkUnlock
      Abort "Close LingKong Desktop, MCP and CLI before trying again."
    ${EndIf}
    Sleep 250
    Goto lk_wait
  lk_ready:
!macroend

!macro LkBackup File
  ; Remove only our old destinations. Never overwrite through an existing
  ; hard link or a junction in the backup directory.
  Delete "$INSTDIR\previous\${File}"
  System::Call 'kernel32::CopyFileW(w "$INSTDIR\${File}", w "$INSTDIR\previous\${File}", i 1) i.r0'
  ${If} $0 == 0
    Goto lk_backup_failed
  ${EndIf}
!macroend

!macro LkDeleteBackup File
  Delete "$INSTDIR\previous\${File}"
!macroend

!macro LkRestoreProgram File
  Delete "$INSTDIR\${File}"
  System::Call 'kernel32::CopyFileW(w "$INSTDIR\previous\${File}", w "$INSTDIR\${File}", i 1) i.r0'
  ${If} $0 == 0
    StrCpy $1 0
  ${EndIf}
!macroend

!macro LkRemovePartial File
  Delete "$INSTDIR\${File}"
!macroend

!macro LkCheckProgram File
  IfFileExists "$INSTDIR\${File}" +2
  Abort "Installation did not finish. Missing ${File}."
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro LkLockPrograms
  StrCpy $LkRestore 0
  ${If} $2 == 4
    CreateDirectory "$INSTDIR\previous"
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\previous") i.r0'
    IntOp $0 $0 & 0x410
    ${If} $0 != 16
      Goto lk_backup_failed
    ${EndIf}
    Delete "$INSTDIR\previous\.complete"
    IfFileExists "$INSTDIR\previous\.complete" lk_backup_failed
    !insertmacro LkPrograms LkBackup
    StrCpy $LkOldVersion ""
    ${If} ${FileExists} "$INSTDIR\.lingkong-installed"
      ClearErrors
      FileOpen $0 "$INSTDIR\.lingkong-installed" r
      IfErrors lk_backup_failed
      FileRead $0 $LkOldVersion
      FileClose $0
      IfErrors lk_backup_failed
    ${EndIf}
    ; Publish the completion marker only after all four copies succeeded.
    ; It contains the old managed version (empty for a portable install).
    Delete "$INSTDIR\previous\.complete.tmp"
    IfFileExists "$INSTDIR\previous\.complete.tmp" lk_backup_failed
    ClearErrors
    FileOpen $0 "$INSTDIR\previous\.complete.tmp" w
    IfErrors lk_backup_failed
    FileWrite $0 "$LkOldVersion"
    FileClose $0
    IfErrors lk_backup_failed
    Rename "$INSTDIR\previous\.complete.tmp" "$INSTDIR\previous\.complete"
    IfErrors lk_backup_failed
    StrCpy $LkRestore 1
  ${ElseIf} $2 != 0
    Abort "Incomplete LingKong installation. Restore the previous version first."
  ${Else}
    ; A failed first install must not strand a partial set of executables.
    StrCpy $LkRestore 2
  ${EndIf}
  Goto lk_install
  lk_backup_failed:
    Abort "Could not save a complete backup. The installed version has not been changed."
  lk_install:
    ClearErrors
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro LkPrograms LkCheckProgram
  Delete "$INSTDIR\.lingkong-installed.tmp"
  IfFileExists "$INSTDIR\.lingkong-installed.tmp" lk_mark_failed
  ClearErrors
  FileOpen $0 "$INSTDIR\.lingkong-installed.tmp" w
  IfErrors lk_mark_failed
  FileWrite $0 "${VERSION}$\r$\n"
  FileClose $0
  IfErrors lk_mark_failed
  Delete "$INSTDIR\.lingkong-installed"
  ClearErrors
  Rename "$INSTDIR\.lingkong-installed.tmp" "$INSTDIR\.lingkong-installed"
  IfErrors lk_mark_failed
  StrCpy $LkRestore 0
  !insertmacro LkUnlock
  Goto lk_done
  lk_mark_failed:
    Abort "Could not mark this installation as complete."
  lk_done:
!macroend

; Tauri owns .onInstSuccess. This handler covers normal installer failures
; after the backup is complete. Keep previous for recovery after power loss.
Function .onInstFailed
  ${If} $LkRestore == 1
    StrCpy $1 1
    !insertmacro LkPrograms LkRestoreProgram
    Delete "$INSTDIR\.lingkong-installed"
    ${If} $1 == 1
    ${AndIf} $LkOldVersion != ""
      System::Call 'kernel32::CopyFileW(w "$INSTDIR\previous\.complete", w "$INSTDIR\.lingkong-installed", i 1) i.r0'
    ${EndIf}
  ${ElseIf} $LkRestore == 2
    !insertmacro LkPrograms LkRemovePartial
  ${EndIf}
  !insertmacro LkUnlock
FunctionEnd

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro LkLockPrograms
  ClearErrors
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Delete "$INSTDIR\.lingkong-installed"
  Delete "$INSTDIR\.lingkong-installed.tmp"
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\previous") i.r0'
  IntOp $0 $0 & 0x410
  ${If} $0 == 16
    Delete "$INSTDIR\previous\.complete"
    Delete "$INSTDIR\previous\.complete.tmp"
    !insertmacro LkPrograms LkDeleteBackup
    RMDir "$INSTDIR\previous"
  ${EndIf}
  !insertmacro LkUnlock
  RMDir "$INSTDIR"
  ClearErrors
!macroend
