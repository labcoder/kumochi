Unicode true
!include "FileFunc.nsh"
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!include "WinMessages.nsh"
Name "${PRODUCT_NAME}"
OutFile "${SETUP_EXE}"
VIProductVersion "${FILE_VERSION}"
VIAddVersionKey "FileDescription" "${PRODUCT_NAME}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
!define ENTRY_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"
InstallDir "$LOCALAPPDATA\Programs\${PRODUCT_NAME}"
; The last copy installed, so an update needs no browsing.
InstallDirRegKey HKCU "${ENTRY_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /FINAL /SOLID bzip2
XPStyle on
ManifestDPIAware true
SetFont "Segoe UI" 9
Icon "${ICON}"
UninstallIcon "${ICON}"
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow
!include "${__FILEDIR__}\look.nsh"
; These two change while Setup runs. Empty keeps NSIS's own.
MiscButtonText "" "" "$CancelText" "$CloseText"
; The headings name the page, so the title is the product's name alone.
SubCaption 2 " "
SubCaption 3 " "
SubCaption 4 " "
UninstallSubCaption 0 " "
UninstallSubCaption 1 " "
UninstallSubCaption 2 " "

Page directory "" ShowFolder
Page instfiles "" ShowInstall ShowInstalled
UninstPage uninstConfirm "" un.ShowBox un.ReadBox
UninstPage instfiles "" un.ShowUninstall un.ShowUninstalled

LoadLanguageFile "${NSISDIR}\Contrib\Language files\English.nlf"
!include "${__FILEDIR__}\..\..\locales\en\installer.nsh"
; Every Spanish Windows uses this one; any other language gets the first, English.
LoadLanguageFile "${NSISDIR}\Contrib\Language files\Spanish.nlf"
!include /CHARSET=UTF8 "${__FILEDIR__}\..\..\locales\es\installer.nsh"
DirText "$(InstallFolder)"
UninstallText "$(UninstallPage)"
!define UNINSTALL_EXE "Uninstall.exe"
!define INSTALL_RECORD "${PRODUCT_NAME}.install.ini"
!define STAGED "${PRODUCT_NAME}.update"
; The pair of programs an update replaced, kept for going back.
!define PREVIOUS "${PRODUCT_NAME}.previous"
!define SHORTCUT "$SMPROGRAMS\${PRODUCT_NAME}.lnk"
!define /math PAYLOAD_KB ${PAYLOAD_BYTES} / 1024
; The brain's highest answer: every bit it can add.
!define /math UNINSTALL_MOST ${UNINSTALL_DONE} + 511
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

; 1 once the staging folder is this Setup's to clean up.
Var Staging
; 1 for an install that isn't finished, also when an earlier Setup began it.
Var New
; The uninstaller's box, and whether it was ticked. A silent uninstall has neither.
Var DeleteBox
Var DeleteData
; The done page's box. A silent Setup has none.
Var OpenBox
; 1 when Kumochi started this Setup to update the copy it runs from (${SETUP_UPDATE_FLAG}): it
; makes no new copy, waits for Kumochi to close, asks both new programs whether they run here,
; keeps the pair it replaces, and opens Kumochi again however it ends.
Var Update
; How many more half seconds an update waits for Kumochi to close: 15 s in all, before it
; replaces anything and before it opens Kumochi again.
Var Waits
; How long a new program has to answer an update's check before it is ended, in milliseconds.
!define CHECK_LIMIT 30000

; Every file but the brain, which Uninstall keeps until last.
!macro PayloadButBrain operation
  !insertmacro ${operation} "${SHELL_EXE}"
  !insertmacro ${operation} "LICENSE.txt"
  !insertmacro ${operation} "third-party.txt"
  !insertmacro ${operation} "parakeet-license.txt"
  !insertmacro ${operation} "phonon-license.txt"
  !insertmacro ${operation} "supertonic-license.txt"
  !insertmacro ${operation} "lfm3-audio-license.txt"
!macroend

!macro Payload operation
  !insertmacro PayloadButBrain ${operation}
  !insertmacro ${operation} "${BRAIN_EXE}"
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
  Push "${name}"
  Call PutInPlace
  StrCmp $0 0 halfway
!macroend

; How often a file is tried before Setup gives up on putting it in place, a tenth of a second
; apart: 3 s [guess].
!define PLACE_TRIES 30

; Renames the staged file whose name is on the stack over the installed one, and leaves 0 in $0
; when it couldn't. A program that ran a moment ago, as both do for an update's check, and one a
; virus scanner reads can be renamed but not replaced until they are let go. So one refusal
; isn't the end: the same rename is tried again until it works or its tries are used up.
Function PutInPlace
  Exch $1
  Push $2
  StrCpy $2 ${PLACE_TRIES}
  again:
    System::Call 'kernel32::MoveFileExW(w "$INSTDIR\${STAGED}\$1", w "$INSTDIR\$1", i 9) i .r0'
    StrCmp $0 0 0 placed
    IntOp $2 $2 - 1
    IntCmp $2 0 placed placed
    Sleep 100
    Goto again
  placed:
  Pop $2
  Pop $1
FunctionEnd

; Copies an installed program aside while it is still in place, so its place is never empty. The
; name an earlier update kept goes first, as itself, and the copy is made only where no name is:
; a link there is removed and never written through.
!macro KeepFile name
  System::Call 'kernel32::DeleteFileW(w "$INSTDIR\${PREVIOUS}\${name}")'
  System::Call 'kernel32::CopyFileW(w "$INSTDIR\${name}", w "$INSTDIR\${PREVIOUS}\${name}", i 1) i .r0'
  StrCmp $0 0 failed
!macroend

; Asks a staged program whether it runs here, and goes to `failed` unless it says so in time. Its
; time over, it is ended before Setup goes on.
!macro CheckStaged name
  nsExec::Exec /TIMEOUT=${CHECK_LIMIT} '"$INSTDIR\${STAGED}\${name}" ${CHECK_ARG}'
  Pop $0
  StrCmp $0 ${CHECK_OK} 0 failed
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

; Goes to `inside` if `path` is `folder` or in it.
; shortcut: it compares spellings, so a link or a short (8.3) name isn't seen through; resolve both
; paths first if anyone installs that way.
!macro RefuseInside path folder inside
  StrLen $4 "${folder}\"
  StrCpy $3 "${path}\" $4
  !insertmacro SamePath "${folder}\" +2
    Goto ${inside}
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

; Goes to `held` if something keeps the file from being deleted. A file can be open to others for
; writing and still not for that.
!macro RequireDeletable name held
  IfFileExists "$INSTDIR\${name}" 0 "${name}_deletable"
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${name}", i 0x10000, i 7, p 0, i 3, i 0, p 0) p .r0'
    StrCmp $0 -1 ${held}
    System::Call 'kernel32::CloseHandle(p r0)'
  "${name}_deletable:"
!macroend

; Leaves 1 in $1 if the install folder and one of the profile's two folders are the same or one holds
; the other: deleting a profile would take the program with it.
Function OverlapsProfile
  Push $3
  !insertmacro RefuseInside "$INSTDIR" "$LOCALAPPDATA\${PRODUCT_NAME}" overlaps
  !insertmacro RefuseInside "$LOCALAPPDATA\${PRODUCT_NAME}" "$INSTDIR" overlaps
  !insertmacro RefuseInside "$INSTDIR" "$APPDATA\${PRODUCT_NAME}" overlaps
  !insertmacro RefuseInside "$APPDATA\${PRODUCT_NAME}" "$INSTDIR" overlaps
  StrCpy $1 0
  Goto compared
  overlaps:
  StrCpy $1 1
  compared:
  Pop $3
FunctionEnd

!insertmacro Look "" ".onGUIInit"
!insertmacro Look "un." "un.onGUIInit"

Function ShowFolder
  StrCpy $CloseText "$(FinishButton)"
  Push "$(SetupHeading)"
  Call ShowPage
  !insertmacro PlaceControl $Page 1020 28 238 524 58
  ; First in the page's order, so the folder field after it takes its caption as a name.
  System::Call 'user32::SetWindowPos(p r1, p 0, i 0, i 0, i 0, i 0, i 0x13)'
  !insertmacro PlaceControl $Page 1001 451 254 88 28
  !insertmacro PlaceControl $Page 1023 28 313 524 16
  !insertmacro PlaceControl $Page 1024 28 329 524 16
  !insertmacro Colour $Page 1020 000000 ${CREAM}
  !insertmacro Colour $Page 1001 "" ${CREAM}
  !insertmacro Colour $Page 1023 000000 ${CREAM}
  !insertmacro Colour $Page 1024 000000 ${CREAM}
  !insertmacro PlaceControl $Page 1019 41 256 401 24
  ; Selects the path from its end to its start, which brings the start into view.
  SendMessage $1 ${EM_SETSEL} 32767 0
FunctionEnd

Function ShowInstall
  Push "$(InstallHeading)"
  Call ShowWork
FunctionEnd

; Gives a full disk as the reason, if nothing else is known and what's still missing doesn't fit there.
; NSIS itself stops Setup on a failed write, and says only which file. The staged files are still there.
Function FindFullDisk
  StrCmp $Reason "" 0 known
  StrCmp $Staging 1 0 known
  ${GetSize} "$INSTDIR\${STAGED}" "/S=0B" $0 $1 $2
  IntOp $0 ${PAYLOAD_BYTES} - $0
  System::Call 'kernel32::GetDiskFreeSpaceExW(w "$INSTDIR", *l .r1, p 0, p 0) i .r2'
  StrCmp $2 0 known
  System::Int64Op $0 > $1
  Pop $0
  StrCmp $0 1 0 known
    StrCpy $Reason "$(DiskFull)"
  known:
FunctionEnd

Function ShowInstalled
  IfAbort stopped
    StrCpy $6 "$(OpenApp)"
    !insertmacro AddBox 234
    StrCpy $OpenBox $6
    SendMessage $OpenBox ${BM_SETCHECK} ${BST_CHECKED} 0
    Push "$(DoneHeading)"
    Push "done"
    Goto show
  stopped:
    Call FindFullDisk
    Push "$(StoppedHeading)"
    Push "failed"
  show:
  Call ShowEnd
FunctionEnd

Function .onInit
  StrCpy $Waits 30
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "${SETUP_UPDATE_FLAG}" $1
  IfErrors started
    StrCpy $Update 1
    ; Kumochi hands an update the install's lock as Setup's input (-10). Setup alone holds it:
    ; no program Setup starts inherits it (flag 1), so the lock ends when Setup does.
    System::Call 'kernel32::GetStdHandle(i -10) p .r0'
    System::Call 'kernel32::SetHandleInformation(p r0, i 1, i 0)'
  started:
FunctionEnd

; An update opens Kumochi again, with the flag that keeps that start from installing: after one
; that failed, the old copy opens as usual and tries again at a later start. The Kumochi that
; asked may still be closing when Setup stops early, and one opened beside it would end at once,
; so it gets the rest of its 15 s to go first.
Function Reopen
  StrCmp $Update 1 0 reopened
  closed:
  !insertmacro RequireClosed "${SHELL_EXE}"
  Goto reopen
  open:
    IntOp $Waits $Waits - 1
    IntCmp $Waits 0 reopen reopen
    Sleep 500
    Goto closed
  reopen:
  Exec '"$INSTDIR\${SHELL_EXE}" ${SHELL_AFTER_UPDATE}'
  reopened:
FunctionEnd

; Runs when the person leaves the done page, and at the end of a silent Setup. An update that
; went through first uses up its file's tries, before Kumochi opens: the new brain's own
; one-shot finds its offer no longer newer, installs nothing and counts the file as installed,
; so an older copy a person puts back doesn't install it again (docs/development/updates.md).
Function .onInstSuccess
  StrCmp $Update 1 0 counted
    nsExec::Exec /TIMEOUT=${CHECK_LIMIT} '"$INSTDIR\${BRAIN_EXE}" ${UPDATE_INSTALL_ARG}'
    Pop $0
  counted:
  Call Reopen
  StrCmp $OpenBox "" silent
  SendMessage $OpenBox ${BM_GETCHECK} 0 0 $0
  StrCmp $0 ${BST_CHECKED} 0 silent
    Exec '"$INSTDIR\${SHELL_EXE}"'
  silent:
FunctionEnd

Function .onVerifyInstDir
  Call OverlapsProfile
  StrCmp $1 1 invalid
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
; program in place takes its record and folder away; only the uninstaller is placed before the shell.
; While something still holds a staged file, the record stays, so the next Setup can finish.
Function .onInstFailed
  StrCmp $Staging 1 0 untouched
    !insertmacro RefuseStaged untouched
    !insertmacro RemoveStaged
    StrCmp $New 1 0 untouched
    IfFileExists "$INSTDIR\${STAGED}" untouched
    IfFileExists "$INSTDIR\${SHELL_EXE}" untouched
    Delete "$INSTDIR\${UNINSTALL_EXE}"
    Delete "$INSTDIR\${INSTALL_RECORD}"
    RMDir "$INSTDIR"
  untouched:
  Call Reopen
FunctionEnd

Section
  ; An update is of the copy that asked for it.
  StrCmp $Update 1 0 +2
    IfFileExists "$INSTDIR\${INSTALL_RECORD}" 0 failed
  ${GetParent} "$INSTDIR" $3
  StrCmp $3 "" failed
  ; Browse adds the product's name to a chosen folder. If that folder is itself a copy, it's the one
  ; to update.
  IfFileExists "$INSTDIR\${INSTALL_RECORD}" create
  !insertmacro ReadRecord "$3" create
    StrCpy $INSTDIR $3
  create:
  Call OverlapsProfile
  StrCmp $1 1 unavailable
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
  StrCmp $Update 1 0 replace
  ; Before an update replaces anything, both new programs must load on this computer, and the new
  ; brain must know this profile's store, which it can read only once the old brain has closed.
  ; Nobody watches a silent Setup, so Windows shows no box of its own for a program that can't
  ; load or that crashes (0x8003), and neither check waits without an end.
  System::Call 'kernel32::SetErrorMode(i 0x8003)'
  !insertmacro CheckStaged "${SHELL_EXE}"
  !insertmacro CheckStaged "${BRAIN_EXE}"
  !insertmacro RefuseLink "$INSTDIR\${PREVIOUS}" failed
  CreateDirectory "$INSTDIR\${PREVIOUS}"
  !insertmacro KeepFile "${SHELL_EXE}"
  !insertmacro KeepFile "${BRAIN_EXE}"
  replace:
  ; The uninstaller goes first. If Setup stops partway, a new one with an old brain says it can't tell
  ; what's left; an old one with a new brain could remove the app and say nothing of the connections.
  !insertmacro ReplaceFile "${UNINSTALL_EXE}"
  !insertmacro Payload ReplaceFile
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
    ; Kumochi is closing when it asks for an update: Setup gives it 15 s.
    StrCmp $Update 1 0 ask
    IntOp $Waits $Waits - 1
    IntCmp $Waits 0 failed failed
    Sleep 500
    Goto closed
  ask:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillOpen)" /SD IDCANCEL IDRETRY closed
    StrCpy $Reason "$(StoppedOpen)"
    Goto failed
  other_account:
    StrCpy $Reason "$(OtherAccount)"
    MessageBox MB_OK|MB_ICONSTOP "$Reason" /SD IDOK
    Goto failed
  unavailable:
    StrCpy $Reason "$(InstallDirectoryExists)"
    MessageBox MB_OK|MB_ICONSTOP "$Reason" /SD IDOK
    Goto failed
  halfway:
    StrCpy $Reason "$(UpdateFilesRemain)"
    MessageBox MB_OK|MB_ICONSTOP "$Reason" /SD IDOK
    ; The brain goes last, so it is still the old one. An update puts the shell it kept back
    ; beside it: the pair that opens next is one build, and its About says the update failed.
    ; It is copied beside its place and renamed over, as every replacement is, so a stop in the
    ; middle leaves no half program.
    StrCmp $Update 1 0 failed
    System::Call 'kernel32::CopyFileW(w "$INSTDIR\${PREVIOUS}\${SHELL_EXE}", w "$INSTDIR\${STAGED}\${SHELL_EXE}", i 0) i .r0'
    StrCmp $0 0 mixed
    Push "${SHELL_EXE}"
    Call PutInPlace
    StrCmp $0 0 0 failed
  mixed:
    ; The new shell stayed beside the old brain, which Kumochi finds at its next start. Setup's
    ; exit code says so, the one thing a silent Setup leaves.
    SetErrorLevel 3
    Abort
  failed:
    SetErrorLevel 2
    Abort
  done:
SectionEnd

; The page that asks: the box is below the folder (1029 and 1000).
Function un.ShowBox
  StrCpy $CloseText "$(CloseButton)"
  Push "$(UninstallHeading)"
  Call un.ShowPage
  ; Five lines, in Spanish, down to the folder's label.
  !insertmacro PlaceControl $Page 1006 28 176 524 80
  !insertmacro PlaceControl $Page 1029 28 260 136 16
  !insertmacro PlaceControl $Page 1000 166 256 386 24
  !insertmacro Colour $Page 1029 000000 ${CREAM}
  StrCpy $6 "$(DeleteData)"
  !insertmacro AddBox 299
  StrCpy $DeleteBox $6
FunctionEnd

Function un.ShowUninstall
  Push "$(UninstallingHeading)"
  Call un.ShowWork
FunctionEnd

Function un.ShowUninstalled
  IfAbort stopped
    Push "$(UninstalledHeading)"
    Push "ready"
    Goto show
  stopped:
    Push "$(UninstallStoppedHeading)"
    Push "failed"
  show:
  Call un.ShowEnd
FunctionEnd

Function un.ReadBox
  SendMessage $DeleteBox ${BM_GETCHECK} 0 0 $DeleteData
  closed:
  !insertmacro RequireClosed "${SHELL_EXE}"
  !insertmacro RequireClosed "${BRAIN_EXE}"
  Return
  open:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillOpen)" IDRETRY closed
    Abort
FunctionEnd

; Adds `name` to the message in $1 if the brain's exit code in $5 has `bit`.
!macro Remaining bit name
  IntOp $0 $5 & ${bit}
  StrCmp $0 0 +2
    StrCpy $1 "$1$\r$\n- ${name}"
!macroend

; Shows a text, and keeps it for the last page unless that has one already.
!macro Tell icon text
  MessageBox MB_OK|${icon} "${text}" /SD IDOK
  StrCmp $Reason "" 0 +2
    StrCpy $Reason "${text}"
!macroend

Section "Uninstall"
  !insertmacro ReadRecord "$INSTDIR" refuse
  StrCmp $0 $LOCALAPPDATA 0 other_account
  StrCpy $2 0
  connections:
  StrCpy $Reason ""
  !insertmacro RequireClosed "${SHELL_EXE}"
  !insertmacro RequireClosed "${BRAIN_EXE}"
  ; Only the brain knows what a profile holds, so this comes before any file goes. The brain checks
  ; again that Kumochi is closed, under the profile's lock.
  StrCpy $3 ${UNINSTALL_KEEP}
  StrCmp $DeleteData ${BST_CHECKED} 0 +2
    StrCpy $3 ${UNINSTALL_DELETE}
  ClearErrors
  ExecWait '"$INSTDIR\${BRAIN_EXE}" ${UNINSTALL_ARG} $3' $5
  IfErrors unknown
  StrCmp $5 ${UNINSTALL_OPEN} open
  ; An older brain takes the argument for a normal start, which can end with 0 and never this high.
  IntCmp $5 ${UNINSTALL_DONE} 0 unknown
  IntCmp $5 ${UNINSTALL_MOST} 0 0 unknown
  IntOp $0 $5 & 127
  StrCmp $0 0 0 left
    ; Deleting the whole profile has taken the workers' containers too.
    StrCmp $3 ${UNINSTALL_DELETE} forgotten remove
  left:
    StrCpy $1 "$(UninstallLeft)"
    !insertmacro Remaining 1 "$(LeftHistory)"
    !insertmacro Remaining 2 "$(LeftConnections)"
    !insertmacro Remaining 4 "$(LeftClaudeSignIn)"
    !insertmacro Remaining 8 "$(LeftSettings)"
    !insertmacro Remaining 16 "$(LeftLogs)"
    !insertmacro Remaining 32 "$(LeftModels)"
    !insertmacro Remaining 64 "$(LeftOther)"
    Goto ask
  unknown:
    StrCpy $5 0
    StrCpy $1 "$(UninstallUnknown)"
  ask:
    StrCpy $Reason $1
    MessageBox MB_ABORTRETRYIGNORE|MB_ICONEXCLAMATION "$1$\r$\n$\r$\n$(UninstallChoices)" /SD IDABORT IDRETRY connections IDIGNORE remove
    Goto keep
  open:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillOpen)" /SD IDCANCEL IDRETRY connections
  keep:
    SetErrorLevel 2
    Abort
  remove:
  ; The workers' containers are outside $INSTDIR, and only the brain knows their names.
  ExecWait '"$INSTDIR\${BRAIN_EXE}" ${FORGET_CONTAINERS_ARG}' $2
  IfErrors 0 forgotten
    StrCpy $2 1
    ClearErrors
  forgotten:
  !insertmacro RefuseStaged staged_kept
  !insertmacro RemoveStaged
  staged_kept:
  ; The kept pair goes by its own two names in Setup's own folder: behind a link nothing is
  ; removed, and a name that is a link goes as itself.
  !insertmacro RefuseLink "$INSTDIR\${PREVIOUS}" previous_kept
  System::Call 'kernel32::DeleteFileW(w "$INSTDIR\${PREVIOUS}\${SHELL_EXE}")'
  System::Call 'kernel32::DeleteFileW(w "$INSTDIR\${PREVIOUS}\${BRAIN_EXE}")'
  RMDir "$INSTDIR\${PREVIOUS}"
  previous_kept:
  ClearErrors
  !insertmacro PayloadButBrain RemoveFile
  IfErrors failed
  ; These three go after the entry in Installed apps, so a second try from there always has them.
  ; Something holding one is found now, while there still is an entry.
  !insertmacro RequireDeletable "${BRAIN_EXE}" failed
  !insertmacro RequireDeletable "${UNINSTALL_EXE}" failed
  !insertmacro RequireDeletable "${INSTALL_RECORD}" failed
  ; As in Setup, the entry says whose it and the shortcut are.
  ReadRegStr $3 HKCU "${ENTRY_KEY}" "InstallLocation"
  !insertmacro SamePath "$INSTDIR" entry_kept
    Delete "${SHORTCUT}"
    ClearErrors
    DeleteRegKey HKCU "${ENTRY_KEY}"
    IfErrors failed
  entry_kept:
  ClearErrors
  !insertmacro RemoveFile "${BRAIN_EXE}"
  IfErrors failed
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
  IntOp $0 $5 & ${UNINSTALL_OTHERS}
  StrCmp $0 0 +4
    !insertmacro Tell MB_ICONINFORMATION "$(UnrecordedSignIns)"
  IntOp $0 $5 & ${UNINSTALL_OWED}
  StrCmp $0 0 +5
    !insertmacro Tell MB_ICONINFORMATION "$(EraseOwed)"
    SetErrorLevel 2
  StrCmp $2 0 done
    !insertmacro Tell MB_ICONEXCLAMATION "$(WorkerFoldersRemain)"
    SetErrorLevel 2
    Goto done
  refuse:
    StrCpy $Reason "$(InstallRecordMissing)"
    MessageBox MB_OK|MB_ICONSTOP "$Reason" /SD IDOK
    SetErrorLevel 2
    Abort
  other_account:
    StrCpy $Reason "$(OtherAccount)"
    MessageBox MB_OK|MB_ICONSTOP "$Reason" /SD IDOK
    SetErrorLevel 2
    Abort
  failed:
    StrCpy $Reason "$(UninstallFilesRemain)"
    MessageBox MB_OK|MB_ICONSTOP "$Reason" /SD IDOK
    SetErrorLevel 2
    Abort
  done:
SectionEnd
