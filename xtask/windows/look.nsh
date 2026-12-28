; How Setup's and Uninstall's pages look: one sky under the whole window, with Windows' own controls on
; it. Places are in pixels at 100%, scaled to the display. The sky is flat from y 226 down, because check
; boxes, group captions and buttons paint a background of their own and can only match one colour.
!define CREAM "FFF3EC"

; The display's pixels per inch; 96 is 100%.
Var Dpi
; 1 for Windows' own colours and no picture. The picture and the words' colours always go together.
Var Plain
Var Sky
Var Page
Var Heading
; The two buttons' words on the page that ends Setup or Uninstall.
Var CancelText
Var CloseText
; Why it stopped, or what an uninstall left, if a message said so.
Var Reason

!macro Scale value result
  IntOp ${result} ${value} * $Dpi
  IntOp ${result} ${result} / 96
!macroend

!macro Place window x y width height
  !insertmacro Scale ${x} $2
  !insertmacro Scale ${y} $3
  !insertmacro Scale ${width} $4
  !insertmacro Scale ${height} $5
  System::Call 'user32::SetWindowPos(p ${window}, p 0, i r2, i r3, i r4, i r5, i 0x14)'
!macroend

!macro PlaceControl parent id x y width height
  GetDlgItem $1 ${parent} ${id}
  !insertmacro Place $1 ${x} ${y} ${width} ${height}
!macroend

!macro HideControl parent id
  GetDlgItem $1 ${parent} ${id}
  ShowWindow $1 0
!macroend

; Colours a control, unless Windows' own colours are in use.
!macro Colour parent id text background
  StrCmp $Plain 1 +3
    GetDlgItem $1 ${parent} ${id}
    SetCtlColors $1 "${text}" "${background}"
!macroend

; A box on the page that Tab reaches (0x10000) and that ticks itself (3), with its label in $6. Leaves it
; in $6.
!macro AddBox y
  System::Call 'user32::CreateWindowExW(i 0, w "BUTTON", w r6, i 0x50010003, i 0, i 0, i 0, i 0, p $Page, p 0, p 0, p 0) p .r6'
  SendMessage $Page ${WM_GETFONT} 0 0 $1
  SendMessage $6 ${WM_SETFONT} $1 1
  StrCmp $Plain 1 +2
    SetCtlColors $6 000000 ${CREAM}
  !insertmacro Place $6 28 ${y} 524 16
!macroend

!macro Pictures scale names
  File "/oname=$PLUGINSDIR\sky.png" "${PICTURES}\sky-${scale}.png"
  File "/oname=$PLUGINSDIR\ready.png" "${PICTURES}\ready-${scale}.png"
  File "/oname=$PLUGINSDIR\working.png" "${PICTURES}\working-${scale}.png"
  File "/oname=$PLUGINSDIR\failed.png" "${PICTURES}\failed-${scale}.png"
  !if "${names}" == ""
    File "/oname=$PLUGINSDIR\done.png" "${PICTURES}\done-${scale}.png"
  !endif
!macroend

; Draws a picture on the bitmap in $2. Goes to `missing` if it can't be read or drawn.
!macro Draw file x y width height missing
  System::Call 'gdiplus::GdipCreateBitmapFromFile(w "${file}", *p .r3) i .r4'
  StrCmp $4 0 0 ${missing}
  System::Call 'gdiplus::GdipDrawImageRectI(p r2, p r3, i ${x}, i ${y}, i ${width}, i ${height}) i .r4'
  System::Call 'gdiplus::GdipDisposeImage(p r3)'
  StrCmp $4 0 0 ${missing}
!macroend

; `un` is "un." for Uninstall's copies of these functions, as NSIS wants, and empty for Setup's.
!macro Look un callback
; Shows the sky with the Kumo named on the stack. Leaves 0 in $5 if it couldn't be drawn.
Function ${un}ShowKumo
  Pop $0
  StrCpy $5 0
  !insertmacro Scale 580 $6
  !insertmacro Scale 410 $7
  System::Call 'gdiplus::GdipCreateBitmapFromScan0(i r6, i r7, i 0, i 0x21808, p 0, *p .r1) i .r4'
  StrCmp $4 0 0 gone
  System::Call 'gdiplus::GdipGetImageGraphicsContext(p r1, *p .r2)'
  System::Call 'gdiplus::GdipGraphicsClear(p r2, i 0xFF${CREAM})'
  System::Call 'gdiplus::GdipSetInterpolationMode(p r2, i 7)'
  System::Call 'gdiplus::GdipSetPixelOffsetMode(p r2, i 2)'
  ; A pixel over each edge, or scaling would let the cream shine through there.
  !insertmacro Scale 226 $7
  IntOp $6 $6 + 2
  IntOp $7 $7 + 2
  !insertmacro Draw "$PLUGINSDIR\sky.png" -1 -1 $6 $7 missing
  !insertmacro Scale 350 $6
  !insertmacro Scale 224 $8
  !insertmacro Scale 170 $9
  !insertmacro Draw "$PLUGINSDIR\$0.png" $6 0 $8 $9 missing
  ; The line above the buttons.
  !insertmacro Scale 354 $7
  !insertmacro Scale 580 $8
  !insertmacro Scale 1 $9
  System::Call 'gdiplus::GdipCreateSolidFill(i 0xFFEBD9CF, *p .r3)'
  System::Call 'gdiplus::GdipFillRectangleI(p r2, p r3, i 0, i r7, i r8, i r9)'
  System::Call 'gdiplus::GdipDeleteBrush(p r3)'
  System::Call 'gdiplus::GdipCreateHBITMAPFromBitmap(p r1, *p .r5, i 0xFF${CREAM})'
  missing:
  System::Call 'gdiplus::GdipDeleteGraphics(p r2)'
  System::Call 'gdiplus::GdipDisposeImage(p r1)'
  StrCmp $5 0 gone
  SendMessage $Sky 0x172 0 $5 $0
  System::Call 'gdi32::DeleteObject(p r0)'
  gone:
FunctionEnd

; Makes the stock window the size of the pages, and lays the sky under it.
Function ${callback}
  ; NSIS says so and closes the window if it can't write its plug-in or a picture. Without this it would
  ; end with 0.
  SetErrorLevel 2
  StrCpy $CancelText "$(CancelButton)"
  System::Call 'user32::GetDpiForSystem() i .r0'
  StrCpy $Dpi $0
  ; Read once: SPI_GETHIGHCONTRAST, HCF_HIGHCONTRASTON.
  System::Call '*(i 12, i 0, p 0) p .r1'
  System::Call 'user32::SystemParametersInfoW(i 0x42, i 12, p r1, i 0)'
  System::Call '*$1(i, i .r2, p)'
  System::Free $1
  IntOp $Plain $2 & 1

  ; The client area becomes 580 x 410, about the same middle.
  System::Call '*(i, i, i, i) p .r1'
  System::Call 'user32::GetClientRect(p $HWNDPARENT, p r1)'
  System::Call '*$1(i, i, i .r2, i .r3)'
  System::Call 'user32::GetWindowRect(p $HWNDPARENT, p r1)'
  System::Call '*$1(i .r6, i .r7, i .r8, i .r9)'
  System::Free $1
  !insertmacro Scale 580 $4
  !insertmacro Scale 410 $5
  IntOp $2 $4 - $2
  IntOp $3 $5 - $3
  IntOp $8 $8 - $6
  IntOp $8 $8 + $2
  IntOp $9 $9 - $7
  IntOp $9 $9 + $3
  IntOp $2 $2 / 2
  IntOp $6 $6 - $2
  IntOp $3 $3 / 2
  IntOp $7 $7 - $3
  System::Call 'user32::SetWindowPos(p $HWNDPARENT, p 0, i r6, i r7, i r8, i r9, i 0x14)'
  !insertmacro PlaceControl $HWNDPARENT 1018 0 0 580 354
  !insertmacro PlaceControl $HWNDPARENT 65535 0 354 580 2
  !insertmacro PlaceControl $HWNDPARENT 1 380 368 88 28
  !insertmacro PlaceControl $HWNDPARENT 2 476 368 88 28
  ; NSIS shows Back again on the last page, where it does nothing.
  !insertmacro PlaceControl $HWNDPARENT 3 0 0 0 0
  !insertmacro HideControl $HWNDPARENT 1028

  ; NSIS sets the large icon only, and Windows would shrink that one for the title bar.
  System::Call 'kernel32::GetModuleHandleW(p 0) p .r0'
  System::Call 'user32::GetSystemMetrics(i 49) i .r1'
  System::Call 'user32::LoadImageW(p r0, p 103, i 1, i r1, i r1, i 0) p .r0'
  SendMessage $HWNDPARENT ${WM_SETICON} 0 $0

  StrCmp $Plain 1 plain
  ReadRegDWORD $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Themes\Personalize" "AppsUseLightTheme"
  ClearErrors
  StrCmp $0 0 0 +2
    System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 20, *i 1, i 4)'

  ; The nearest size, and the larger one halfway: Windows draws a picture better smaller than larger.
  InitPluginsDir
  IntCmp $Dpi 120 medium 0 more
    !insertmacro Pictures 100 "${un}"
    Goto extracted
  more:
  IntCmp $Dpi 168 large 0 large
  medium:
    !insertmacro Pictures 150 "${un}"
    Goto extracted
  large:
    !insertmacro Pictures 200 "${un}"
  extracted:
  SetErrorLevel -1
  System::Call '*(i 1, p 0, i 0, i 0) p .r1'
  System::Call 'gdiplus::GdiplusStartup(*p .r2, p r1, p 0) i .r0'
  System::Free $1
  StrCmp $0 0 0 no_sky
  ; A bitmap control (0xE), first in the window's order: Windows then paints it before everything else.
  System::Call 'user32::CreateWindowExW(i 0, w "STATIC", w "", i 0x5000000E, i 0, i 0, i 0, i 0, p $HWNDPARENT, p 0, p 0, p 0) p .r0'
  StrCpy $Sky $0
  System::Call 'user32::SetWindowPos(p r0, p 0, i 0, i 0, i 0, i 0, i 0x13)'
  Push "ready"
  Call ${un}ShowKumo
  StrCmp $5 0 no_sky
  !insertmacro HideControl $HWNDPARENT 65535
  ; A button's rounded corners show its background.
  !insertmacro Colour $HWNDPARENT 1 "" ${CREAM}
  !insertmacro Colour $HWNDPARENT 2 "" ${CREAM}
  Return
  no_sky:
    StrCpy $Plain 1
  plain:
    SetErrorLevel -1
FunctionEnd

; Lays out what every page has: the heading named on the stack, and the text below it.
Function ${un}ShowPage
  Pop $6
  FindWindow $Page "#32770" "" $HWNDPARENT
  !insertmacro Place $Page 0 0 580 354
  !insertmacro HideControl $Page 1031
  !insertmacro PlaceControl $Page 1006 28 176 524 64
  !insertmacro Colour $Page 1006 000000 transparent
  System::Call 'user32::CreateWindowExW(i 0, w "STATIC", w r6, i 0x50000000, i 0, i 0, i 0, i 0, p $Page, p 0, p 0, p 0) p .r1'
  StrCpy $Heading $1
  !insertmacro Place $Heading 28 50 320 30
  CreateFont $1 "Segoe UI Semibold" 15 600
  SendMessage $Heading ${WM_SETFONT} $1 1
  StrCmp $Plain 1 +3
    SetCtlColors $Heading F5F3FF transparent
    SetCtlColors $Page "" transparent
FunctionEnd

; The page while the work runs, under the heading on the stack.
Function ${un}ShowWork
  Call ${un}ShowPage
  !insertmacro HideControl $Page 1006
  !insertmacro PlaceControl $Page 1004 28 214 524 16
  !insertmacro HideControl $HWNDPARENT 1
  StrCmp $Plain 1 +3
    Push "working"
    Call ${un}ShowKumo
FunctionEnd

; Turns that page into the last one: the heading is on the stack, under the name of its Kumo. NSIS
; calls this when the work ends, and then leaves only one of the two buttons to press.
Function ${un}ShowEnd
  StrCmp $Plain 1 0 +3
    Pop $0
    Goto +2
    Call ${un}ShowKumo
  Pop $6
  SendMessage $Heading ${WM_SETTEXT} 0 "STR:$6"
  !insertmacro HideControl $Page 1004
  IfAbort stopped
    !insertmacro HideControl $HWNDPARENT 2
    !insertmacro PlaceControl $HWNDPARENT 1 476 368 88 28
    ShowWindow $1 8
    Goto shown
  stopped:
    StrCpy $CancelText "$(CloseButton)"
  shown:
  StrCmp $Reason "" no_reason
    !insertmacro PlaceControl $Page 1006 28 176 524 164
    ; NSIS's label on this page keeps to one line: WS_CHILD and SS_NOPREFIX alone let it wrap.
    System::Call 'user32::SetWindowLongW(p r1, i -16, i 0x40000080)'
    SendMessage $1 ${WM_SETTEXT} 0 "STR:$Reason"
    ShowWindow $1 8
  no_reason:
  ; Everything from the sky up, or a transparent label would keep its old words behind the new.
  System::Call 'user32::RedrawWindow(p $HWNDPARENT, p 0, p 0, i 0x185)'
FunctionEnd
!macroend
