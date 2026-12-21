; Only replace application programs. Settings, SSH profiles, keys and
; authentication data are external to the application directory.
!include "LogicLib.nsh"
!include "TextFunc.nsh"

Var LkLock
Var LkRestore
Var LkOldVersion
Var LkCoreCount
Var LkHadSSH

!macro LkCorePrograms Action
  !insertmacro ${Action} "lingkong.exe"
  !insertmacro ${Action} "lingkong-mcp.exe"
  !insertmacro ${Action} "lingkong-cli.exe"
  !insertmacro ${Action} "WebView2Loader.dll"
!macroend

!macro LkPrograms Action
  !insertmacro LkCorePrograms ${Action}
  !insertmacro ${Action} "lingkong-ssh.exe"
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
    !insertmacro LkCorePrograms LkProbe
    StrCpy $LkCoreCount $2
    !insertmacro LkProbe "lingkong-ssh.exe"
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
      Abort "Close LingKong Desktop, MCP, CLI and SSH before trying again."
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
  ClearErrors
  FileOpen $0 "$INSTDIR\${File}" r
  ${If} ${Errors}
    Abort "Missing or unreadable program: ${File}."
  ${EndIf}
  FileSeek $0 0 END $3
  FileClose $0
  ${If} ${Errors}
  ${OrIf} $3 <= 0
    Abort "Empty or unreadable program: ${File}."
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro LkLockPrograms
  StrCpy $LkRestore 0
  ${If} $LkCoreCount == 4
    ; Check the entire previous set BEFORE invalidating an existing backup.
    ; Four files + an SSH helper is valid only for SSH-capable versions.
    !insertmacro LkCorePrograms LkCheckProgram
    StrCpy $LkHadSSH 0
    ${If} $2 == 5
      !insertmacro LkCheckProgram "lingkong-ssh.exe"
      StrCpy $LkHadSSH 1
    ${EndIf}
    StrCpy $LkOldVersion ""
    ${If} ${FileExists} "$INSTDIR\.lingkong-installed"
      ClearErrors
      FileOpen $0 "$INSTDIR\.lingkong-installed" r
      IfErrors lk_backup_failed
      FileRead $0 $LkOldVersion
      FileClose $0
      IfErrors lk_backup_failed
      ${TrimNewLines} "$LkOldVersion" $3
      ${If} $3 == ""
        Goto lk_incomplete
      ${ElseIf} $3 == "0.8.0"
        ${If} $LkHadSSH != 0
          Goto lk_incomplete
        ${EndIf}
      ${ElseIf} $LkHadSSH == 0
        Goto lk_incomplete
      ${EndIf}
    ${EndIf}
    CreateDirectory "$INSTDIR\previous"
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\previous") i.r0'
    IntOp $0 $0 & 0x410
    ${If} $0 != 16
      Goto lk_backup_failed
    ${EndIf}
    Delete "$INSTDIR\previous\.complete"
    IfFileExists "$INSTDIR\previous\.complete" lk_backup_failed
    !insertmacro LkCorePrograms LkBackup
    ${If} $LkHadSSH == 1
      !insertmacro LkBackup "lingkong-ssh.exe"
    ${Else}
      ; Never restore a stale helper after a downgrade and re-upgrade.
      Delete "$INSTDIR\previous\lingkong-ssh.exe"
      IfFileExists "$INSTDIR\previous\lingkong-ssh.exe" lk_backup_failed
    ${EndIf}
    ; The managed version identifies the expected file set. Preserve the
    ; legacy empty marker for portable 4-file installs. Tag portable 5-file
    ; sets explicitly so a missing helper cannot masquerade as a valid one.
    Delete "$INSTDIR\previous\.complete.tmp"
    IfFileExists "$INSTDIR\previous\.complete.tmp" lk_backup_failed
    ClearErrors
    FileOpen $0 "$INSTDIR\previous\.complete.tmp" w
    IfErrors lk_backup_failed
    ${If} $LkOldVersion == ""
    ${AndIf} $LkHadSSH == 1
      FileWrite $0 "portable-ssh"
    ${Else}
      FileWrite $0 "$LkOldVersion"
    ${EndIf}
    FileClose $0
    IfErrors lk_backup_failed
    Rename "$INSTDIR\previous\.complete.tmp" "$INSTDIR\previous\.complete"
    IfErrors lk_backup_failed
    StrCpy $LkRestore 1
  ${ElseIf} $2 != 0
    Goto lk_incomplete
  ${Else}
    IfFileExists "$INSTDIR\.lingkong-installed" lk_incomplete
    ; A failed first install must not strand a partial set of executables.
    StrCpy $LkRestore 2
  ${EndIf}
  Goto lk_install
  lk_incomplete:
    Abort "Incomplete LingKong installation. Restore the previous version or use a new directory."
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
    !insertmacro LkCorePrograms LkRestoreProgram
    ${If} $LkHadSSH == 1
      !insertmacro LkRestoreProgram "lingkong-ssh.exe"
    ${Else}
      Delete "$INSTDIR\lingkong-ssh.exe"
      ${If} ${FileExists} "$INSTDIR\lingkong-ssh.exe"
        StrCpy $1 0
      ${EndIf}
    ${EndIf}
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
