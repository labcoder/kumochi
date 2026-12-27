Unicode true
!include "FileFunc.nsh"
Name "${PRODUCT_NAME}"
OutFile "${SETUP_EXE}"
InstallDir "$LOCALAPPDATA\Programs\${PRODUCT_NAME}"
RequestExecutionLevel user
SetCompressor /FINAL /SOLID bzip2

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

LoadLanguageFile "${NSISDIR}\Contrib\Language files\English.nlf"
!include "${__FILEDIR__}\..\..\locales\en\installer.nsh"
DirText "$(InstallFolder)"
!define UNINSTALL_EXE "Uninstall.exe"
!define INSTALL_RECORD "${PRODUCT_NAME}.install.ini"
!define STAGED "Update"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

; 1 once the folder is this Setup's to clean up.
Var Staging

!macro Payload operation
  !insertmacro ${operation} "${SHELL_EXE}"
  !insertmacro ${operation} "${BRAIN_EXE}"
  !insertmacro ${operation} "LICENSE.txt"
  !insertmacro ${operation} "third-party.txt"
  !insertmacro ${operation} "parakeet-license.txt"
  !insertmacro ${operation} "phonon-license.txt"
  !insertmacro ${operation} "supertonic-license.txt"
  !insertmacro ${operation} "lfm3-audio-license.txt"
!macroend

!macro InstallFile name
  File "${name}"
!macroend

!macro RemoveFile name
  Delete "$INSTDIR\${name}"
!macroend

; Puts a staged file in its place, over the old one.
!macro ReplaceFile name
  System::Call 'kernel32::MoveFileExW(w "$INSTDIR\${STAGED}\${name}", w "$INSTDIR\${name}", i 9) i .r0'
  StrCmp $0 0 halfway
!macroend

!macro RemoveStagedFile name
  Delete "$INSTDIR\${STAGED}\${name}"
!macroend

!macro RemoveStaged
  SetOutPath "$TEMP"
  !insertmacro Payload RemoveStagedFile
  Delete "$INSTDIR\${STAGED}\${UNINSTALL_EXE}"
  RMDir "$INSTDIR\${STAGED}"
!macroend

; Goes to `other` unless the install record names exactly this folder. Leaves the data folder of
; the Windows account that installed it in $0.
!macro ReadRecord other
  ClearErrors
  ReadINIStr $0 "$INSTDIR\${INSTALL_RECORD}" "Install" "Directory"
  IfErrors ${other}
  System::Call 'kernel32::CompareStringOrdinal(w r0, i -1, w "$INSTDIR", i -1, i 0) i .r1'
  IfErrors ${other}
  StrCmp $1 2 0 ${other}
  ReadINIStr $0 "$INSTDIR\${INSTALL_RECORD}" "Install" "Data"
  IfErrors ${other}
!macroend

; Goes to `open` while the program runs: Windows then lets no one open its file to write.
!macro RequireClosed name
  IfFileExists "$INSTDIR\${name}" 0 "${name}_closed"
    ClearErrors
    FileOpen $0 "$INSTDIR\${name}" a
    IfErrors open
    FileClose $0
  "${name}_closed:"
!macroend

Function .onVerifyInstDir
  IfFileExists "$INSTDIR" 0 valid
    !insertmacro ReadRecord invalid
    Goto valid
  invalid:
    Abort
  valid:
FunctionEnd

; Also runs where NSIS itself stops the section, as it does on a full disk. A new install's folder
; goes if nothing was put in it, so Setup can use it again.
Function .onInstFailed
  StrCmp $Staging 1 0 untouched
    !insertmacro RemoveStaged
    RMDir "$INSTDIR"
  untouched:
FunctionEnd

Section
  ${GetParent} "$INSTDIR" $0
  StrCmp $0 "" failed
  CreateDirectory "$0"
  IfErrors failed
  ; $2 isn't 0 when Setup made the folder: a new install. Otherwise it updates its own copy.
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR", p 0) i .r2'
  IfErrors failed
  StrCmp $2 0 0 stage
  !insertmacro ReadRecord unavailable
  StrCmp $0 $LOCALAPPDATA 0 other_account
  stage:
  StrCpy $Staging 1
  ; Every new file is whole beside the old ones before any of them is replaced.
  !insertmacro RemoveStaged
  ClearErrors
  SetOutPath "$INSTDIR\${STAGED}"
  IfErrors failed
  !insertmacro Payload InstallFile
  IfErrors failed
  ${GetSize} "$INSTDIR\${STAGED}" "/S=0B" $0 $1 $3
  StrCmp $0 "${PAYLOAD_BYTES}" 0 failed
  WriteUninstaller "$INSTDIR\${STAGED}\${UNINSTALL_EXE}"
  IfErrors failed
  StrCmp $2 0 0 record
  closed:
  !insertmacro RequireClosed "${SHELL_EXE}"
  !insertmacro RequireClosed "${BRAIN_EXE}"
  Goto replace
  record:
  FileOpen $0 "$INSTDIR\${INSTALL_RECORD}" w
  IfErrors failed
  FileWriteUTF16LE /BOM $0 ""
  FileClose $0
  IfErrors failed
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "Data" "$LOCALAPPDATA"
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "New" "1"
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "Directory" "$INSTDIR"
  IfErrors failed
  replace:
  !insertmacro Payload ReplaceFile
  !insertmacro ReplaceFile "${UNINSTALL_EXE}"
  !insertmacro RemoveStaged
  ; Open when Windows starts is on for a new install, as its switch in Settings writes it. The entry
  ; is that choice's only record, so an update leaves it alone. An install that stopped halfway is
  ; still new when Setup runs again. If Windows refuses the entry, the switch reads off.
  ReadINIStr $0 "$INSTDIR\${INSTALL_RECORD}" "Install" "New"
  StrCmp $0 1 0 done
    WriteRegStr HKCU "${RUN_KEY}" "${PRODUCT_NAME}" '"$INSTDIR\${SHELL_EXE}"'
    DeleteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "New"
    Goto done
  open:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillOpen)" /SD IDCANCEL IDRETRY closed
    Goto failed
  other_account:
    MessageBox MB_OK|MB_ICONSTOP "$(OtherAccount)" /SD IDOK
    Goto failed
  unavailable:
    MessageBox MB_OK|MB_ICONSTOP "$(InstallDirectoryExists)" /SD IDOK
    Goto failed
  halfway:
    MessageBox MB_OK|MB_ICONSTOP "$(UpdateFilesRemain)" /SD IDOK
  failed:
    SetErrorLevel 2
    Abort
  done:
SectionEnd

Section "Uninstall"
  !insertmacro ReadRecord refuse
  StrCmp $0 $LOCALAPPDATA 0 other_account
  ; The workers' containers are outside $INSTDIR, and only the brain knows their names.
  ExecWait '"$INSTDIR\${BRAIN_EXE}" ${FORGET_CONTAINERS_ARG}' $2
  IfErrors 0 forgotten
    StrCpy $2 1
    ClearErrors
  forgotten:
  !insertmacro RemoveStaged
  ClearErrors
  !insertmacro Payload RemoveFile
  IfErrors failed
  Delete "$INSTDIR\${UNINSTALL_EXE}"
  IfErrors failed
  Delete "$INSTDIR\${INSTALL_RECORD}"
  IfErrors failed
  ; Open when Windows starts is this copy's only if it names this copy's shell. Windows skips an
  ; entry whose file is gone, so one that can't be removed is no failure.
  ReadRegStr $3 HKCU "${RUN_KEY}" "${PRODUCT_NAME}"
  StrCmp $3 '"$INSTDIR\${SHELL_EXE}"' 0 kept
    DeleteRegValue HKCU "${RUN_KEY}" "${PRODUCT_NAME}"
  kept:
  ClearErrors
  SetOutPath "$TEMP"
  RMDir "$INSTDIR"
  StrCmp $2 0 done
    MessageBox MB_OK|MB_ICONEXCLAMATION "$(WorkerFoldersRemain)" /SD IDOK
    SetErrorLevel 2
    Goto done
  refuse:
    MessageBox MB_OK|MB_ICONSTOP "$(InstallRecordMissing)" /SD IDOK
    SetErrorLevel 2
    Abort
  other_account:
    MessageBox MB_OK|MB_ICONSTOP "$(OtherAccount)" /SD IDOK
    SetErrorLevel 2
    Abort
  failed:
    MessageBox MB_OK|MB_ICONSTOP "$(UninstallFilesRemain)" /SD IDOK
    SetErrorLevel 2
    Abort
  done:
SectionEnd
