Unicode true
!include "FileFunc.nsh"
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
Name "${PRODUCT_NAME}"
OutFile "${SETUP_EXE}"
!define ENTRY_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"
InstallDir "$LOCALAPPDATA\Programs\${PRODUCT_NAME}"
; The last copy installed, so an update needs no browsing.
InstallDirRegKey HKCU "${ENTRY_KEY}" "InstallLocation"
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
!define STAGED "${PRODUCT_NAME}.update"
!define SHORTCUT "$SMPROGRAMS\${PRODUCT_NAME}.lnk"
!define /math PAYLOAD_KB ${PAYLOAD_BYTES} / 1024
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

; 1 once the staging folder is this Setup's to clean up.
Var Staging
; 1 for an install that isn't finished, also when an earlier Setup began it.
Var New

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

; The Start menu shortcut, with the app ID the shell gives its windows, so Windows knows them as one
; app. NSIS's own CreateShortcut can't set that.
!macro CreateShortcutWithAppId
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  StrCmp $0 0 no_shortcut
  ${IShellLink::SetPath} $0 '("$INSTDIR\${SHELL_EXE}")'
  ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}",.r1)'
  StrCmp $1 0 save_shortcut
    System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r2'
    System::Call '*(&w${NSIS_MAX_STRLEN} "${APP_ID}")p.r4'
    System::Call '*(&i2 ${VT_LPWSTR},&i6,p r4,p)p.r3'
    ${IPropertyStore::SetValue} $1 '($2,$3)'
    ${IPropertyStore::Commit} $1 ""
    ${IUnknown::Release} $1 ""
    System::Free $2
    System::Free $3
    System::Free $4
  save_shortcut:
  ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
  StrCmp $1 0 release_shortcut
    ${IPersistFile::Save} $1 '("${SHORTCUT}",1)'
    ${IUnknown::Release} $1 ""
  release_shortcut:
  ${IUnknown::Release} $0 ""
  no_shortcut:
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

; Goes to `other` unless the install record in `folder` names exactly that folder. Leaves the data
; folder of the Windows account that installed it in $0.
!macro ReadRecord folder other
  ClearErrors
  ReadINIStr $0 "${folder}\${INSTALL_RECORD}" "Install" "Directory"
  IfErrors ${other}
  System::Call 'kernel32::CompareStringOrdinal(w r0, i -1, w "${folder}", i -1, i 0) i .r1'
  IfErrors ${other}
  StrCmp $1 2 0 ${other}
  ReadINIStr $0 "${folder}\${INSTALL_RECORD}" "Install" "Data"
  IfErrors ${other}
!macroend

; Goes to `other` unless $3 is `text` in any letter case, as Windows compares paths.
!macro SamePath text other
  StrCpy $4 '${text}'
  System::Call 'kernel32::CompareStringOrdinal(w r3, i -1, w r4, i -1, i 1) i .r1'
  StrCmp $1 2 0 ${other}
!macroend

; Goes to `link` if `path` is a junction or a link: what's behind it isn't Setup's.
!macro RefuseLink path link
  System::Call 'kernel32::GetFileAttributesW(w "${path}") i .r1'
  StrCmp $1 -1 +3
    IntOp $1 $1 & 0x400
    StrCmp $1 0 0 ${link}
!macroend

; Goes to `other` if the staging folder is a link or a copy of its own.
!macro RefuseStaged other
  !insertmacro RefuseLink "$INSTDIR\${STAGED}" ${other}
  IfFileExists "$INSTDIR\${STAGED}\${INSTALL_RECORD}" ${other}
!macroend

; Goes to `open` while the program runs or its file can't be changed: Windows then lets no one open
; it to write.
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
    ${DirState} "$INSTDIR" $0
    StrCmp $0 0 valid
    !insertmacro ReadRecord "$INSTDIR" invalid
    Goto valid
  invalid:
    Abort
  valid:
FunctionEnd

; Also runs where NSIS itself stops the section, as it does on a full disk. A new install that put no
; program in place takes its record and folder away; the shell is the first file placed. While
; something still holds a staged file, the record stays, so the next Setup can finish.
Function .onInstFailed
  StrCmp $Staging 1 0 untouched
    !insertmacro RefuseStaged untouched
    !insertmacro RemoveStaged
    StrCmp $New 1 0 untouched
    IfFileExists "$INSTDIR\${STAGED}" untouched
    IfFileExists "$INSTDIR\${SHELL_EXE}" untouched
    Delete "$INSTDIR\${INSTALL_RECORD}"
    RMDir "$INSTDIR"
  untouched:
FunctionEnd

Section
  ${GetParent} "$INSTDIR" $3
  StrCmp $3 "" failed
  ; Browse adds the product's name to a chosen folder. If that folder is itself a copy, it's the one
  ; to update.
  IfFileExists "$INSTDIR\${INSTALL_RECORD}" create
  !insertmacro ReadRecord "$3" create
    StrCpy $INSTDIR $3
  create:
  ClearErrors
  CreateDirectory "$3"
  IfErrors failed
  ; $2 isn't 0 when Setup made the folder: a new install.
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR", p 0) i .r2'
  IfErrors failed
  StrCmp $2 0 0 record
  !insertmacro ReadRecord "$INSTDIR" empty
  StrCmp $0 $LOCALAPPDATA 0 other_account
  ReadINIStr $New "$INSTDIR\${INSTALL_RECORD}" "Install" "New"
  Goto stage
  empty:
  ; An empty folder becomes Setup's by being made again. Removing a link would remove the link itself.
  !insertmacro RefuseLink "$INSTDIR" unavailable
  RMDir "$INSTDIR"
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR", p 0) i .r2'
  StrCmp $2 0 unavailable
  record:
  ; First, so Setup knows the folder again if it's stopped at any point after this.
  StrCpy $New 1
  StrCpy $Staging 1
  ClearErrors
  FileOpen $0 "$INSTDIR\${INSTALL_RECORD}" w
  IfErrors failed
  FileWriteUTF16LE /BOM $0 ""
  FileClose $0
  IfErrors failed
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "Data" "$LOCALAPPDATA"
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "New" "1"
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "Directory" "$INSTDIR"
  IfErrors failed
  stage:
  ; Every new file is whole beside the old ones before any of them is replaced.
  !insertmacro RefuseStaged unavailable
  !insertmacro RemoveStaged
  IfFileExists "$INSTDIR\${STAGED}" unavailable
  StrCpy $Staging 1
  ClearErrors
  SetOutPath "$INSTDIR\${STAGED}"
  IfErrors failed
  !insertmacro Payload InstallFile
  IfErrors failed
  ${GetSize} "$INSTDIR\${STAGED}" "/S=0B" $0 $1 $3
  StrCmp $0 "${PAYLOAD_BYTES}" 0 failed
  WriteUninstaller "$INSTDIR\${STAGED}\${UNINSTALL_EXE}"
  IfErrors failed
  closed:
  !insertmacro RequireClosed "${SHELL_EXE}"
  !insertmacro RequireClosed "${BRAIN_EXE}"
  !insertmacro Payload ReplaceFile
  !insertmacro ReplaceFile "${UNINSTALL_EXE}"
  !insertmacro RemoveStaged
  ; Two copies share the entry in Installed apps and the shortcut, and the entry says whose both are. A
  ; new install takes them; an update leaves another copy's alone. The shortcut names only the shell, so
  ; an update has nothing to change in it, and one the user removed stays away. An install Windows
  ; refuses either for still works.
  StrCmp $New 1 entry
  ReadRegStr $3 HKCU "${ENTRY_KEY}" "InstallLocation"
  StrCmp $3 "" entry
  !insertmacro SamePath "$INSTDIR" startup
  entry:
    WriteRegStr HKCU "${ENTRY_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${ENTRY_KEY}" "DisplayName" "${PRODUCT_NAME}"
    WriteRegStr HKCU "${ENTRY_KEY}" "DisplayIcon" "$INSTDIR\${SHELL_EXE}"
    WriteRegStr HKCU "${ENTRY_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${ENTRY_KEY}" "Publisher" "${PRODUCT_NAME}"
    WriteRegStr HKCU "${ENTRY_KEY}" "UninstallString" '"$INSTDIR\${UNINSTALL_EXE}"'
    WriteRegDWORD HKCU "${ENTRY_KEY}" "EstimatedSize" ${PAYLOAD_KB}
    WriteRegDWORD HKCU "${ENTRY_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${ENTRY_KEY}" "NoRepair" 1
  StrCmp $New 1 0 startup
    !insertmacro CreateShortcutWithAppId
  startup:
  ; Open when Windows starts is on for a new install, as its switch in Settings writes it. The entry
  ; is that choice's only record, so an update leaves it alone, and New goes first: a stop between the
  ; two leaves start-up off, and no later update writes over the user's choice.
  StrCmp $New 1 0 done
    ClearErrors
    DeleteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "New"
    IfErrors done
    WriteRegStr HKCU "${RUN_KEY}" "${PRODUCT_NAME}" '"$INSTDIR\${SHELL_EXE}"'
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
  !insertmacro ReadRecord "$INSTDIR" refuse
  StrCmp $0 $LOCALAPPDATA 0 other_account
  ; The workers' containers are outside $INSTDIR, and only the brain knows their names.
  ExecWait '"$INSTDIR\${BRAIN_EXE}" ${FORGET_CONTAINERS_ARG}' $2
  IfErrors 0 forgotten
    StrCpy $2 1
    ClearErrors
  forgotten:
  !insertmacro RefuseStaged staged_kept
  !insertmacro RemoveStaged
  staged_kept:
  ClearErrors
  !insertmacro Payload RemoveFile
  IfErrors failed
  ; As in Setup, the entry says whose it and the shortcut are. It goes before the uninstaller it runs:
  ; one Windows won't remove still works, and nothing after it can leave one that doesn't.
  ReadRegStr $3 HKCU "${ENTRY_KEY}" "InstallLocation"
  !insertmacro SamePath "$INSTDIR" entry_kept
    Delete "${SHORTCUT}"
    ClearErrors
    DeleteRegKey HKCU "${ENTRY_KEY}"
    IfErrors failed
  entry_kept:
  ClearErrors
  Delete "$INSTDIR\${UNINSTALL_EXE}"
  IfErrors failed
  Delete "$INSTDIR\${INSTALL_RECORD}"
  IfErrors failed
  ; Open when Windows starts is this copy's only if it names this copy's shell. Windows skips an
  ; entry whose file is gone, so one that can't be removed is no failure.
  ReadRegStr $3 HKCU "${RUN_KEY}" "${PRODUCT_NAME}"
  !insertmacro SamePath '"$INSTDIR\${SHELL_EXE}"' kept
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
