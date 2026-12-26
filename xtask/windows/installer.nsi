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
DirText "$(InstallDirectoryExists)"
!define UNINSTALL_EXE "Uninstall.exe"
!define INSTALL_RECORD "${PRODUCT_NAME}.install.ini"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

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

Function .onVerifyInstDir
  IfFileExists "$INSTDIR" 0 valid
    Abort
  valid:
FunctionEnd

Section
  ${GetParent} "$INSTDIR" $0
  StrCmp $0 "" failed
  CreateDirectory "$0"
  IfErrors failed
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR", p 0) i .r0'
  IfErrors failed
  StrCmp $0 0 unavailable
  SetOutPath "$INSTDIR"
  IfErrors failed
  !insertmacro Payload InstallFile
  IfErrors failed
  WriteUninstaller "$INSTDIR\${UNINSTALL_EXE}"
  IfErrors failed
  FileOpen $0 "$INSTDIR\${INSTALL_RECORD}" w
  IfErrors failed
  FileWriteUTF16LE /BOM $0 ""
  FileClose $0
  IfErrors failed
  WriteINIStr "$INSTDIR\${INSTALL_RECORD}" "Install" "Directory" "$INSTDIR"
  IfErrors failed done
  unavailable:
    MessageBox MB_OK|MB_ICONSTOP "$(InstallDirectoryExists)" /SD IDOK
  failed:
    SetErrorLevel 2
    Abort
  done:
SectionEnd

Section "Uninstall"
  ReadINIStr $0 "$INSTDIR\${INSTALL_RECORD}" "Install" "Directory"
  IfErrors refuse
  System::Call 'kernel32::CompareStringOrdinal(w r0, i -1, w "$INSTDIR", i -1, i 0) i .r1'
  IfErrors refuse
  StrCmp $1 2 0 refuse
  ; The workers' containers are outside $INSTDIR, and only the brain knows their names.
  ExecWait '"$INSTDIR\${BRAIN_EXE}" ${FORGET_CONTAINERS_ARG}' $2
  IfErrors 0 forgotten
    StrCpy $2 1
    ClearErrors
  forgotten:
  !insertmacro Payload RemoveFile
  IfErrors failed
  Delete "$INSTDIR\${UNINSTALL_EXE}"
  IfErrors failed
  Delete "$INSTDIR\${INSTALL_RECORD}"
  IfErrors failed
  ; Open when Windows starts is this copy's only if it names this copy's shell. Windows skips an
  ; entry whose file is gone, so one that can't be removed is no failure.
  ReadRegStr $3 HKCU "${RUN_KEY}" "${PRODUCT_NAME}"
  StrCmpS $3 '"$INSTDIR\${SHELL_EXE}"' 0 kept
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
  failed:
    MessageBox MB_OK|MB_ICONSTOP "$(UninstallFilesRemain)" /SD IDOK
    SetErrorLevel 2
    Abort
  done:
SectionEnd
