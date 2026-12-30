; Agents such as Claude Code run this same program as their bridge to Zephium.
; The installer closes those that are in its way, but may not close one whose
; agent runs as administrator, and would stop there with Zephium closed and
; nothing installed. Such a bridge holds one mutex and ends once it sees the
; other (desktop/src/browser_mcp/leave.rs). Where there is none, this takes no
; time.
Var BridgesLeave

!macro ASK_BRIDGES_TO_LEAVE
  Push $R0
  Push $R1
  Push $R2
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "${BUNDLEID}-mcp-leave") p .s'
  Pop $BridgesLeave
  ${For} $R2 1 20
    System::Call 'kernel32::OpenMutexW(i 0x100000, i 0, w "${BUNDLEID}-mcp-raised") p .R0 ?e'
    Pop $R1
    ${If} $R0 P<> 0
      System::Call 'kernel32::CloseHandle(p $R0)'
    ${ElseIf} $R1 = 2 ; No such mutex. A refusal means that there is one.
      ${ExitFor}
    ${EndIf}
    Sleep 250
  ${Next}
  Pop $R2
  Pop $R1
  Pop $R0
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro ASK_BRIDGES_TO_LEAVE
!macroend

; From here on a bridge may start again.
!macro NSIS_HOOK_POSTINSTALL
  System::Call 'kernel32::CloseHandle(p $BridgesLeave)'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro ASK_BRIDGES_TO_LEAVE
!macroend

; Zephium registers itself as a browser per user when asked to become the
; default (desktop/src/default_browser/windows.rs), under names taken from its
; product name so Stable, Nightly and Dev each have their own. Uninstalling
; removes only this product's registration so Default apps never lists a
; browser that is gone.
!macro NSIS_HOOK_POSTUNINSTALL
  Push $R0
  Push $R1
  ; The URL class is the one this product's capabilities name, and only while
  ; it is still the class Zephium wrote for it.
  ReadRegStr $R0 HKCU "Software\Clients\StartMenuInternet\${PRODUCTNAME}\Capabilities\URLAssociations" "https"
  ${If} $R0 != ""
    ReadRegStr $R1 HKCU "Software\Classes\$R0" ""
    ${If} $R1 == "${PRODUCTNAME} Web Page"
      DeleteRegKey HKCU "Software\Classes\$R0"
    ${EndIf}
  ${EndIf}
  DeleteRegKey HKCU "Software\Clients\StartMenuInternet\${PRODUCTNAME}"
  DeleteRegValue HKCU "Software\RegisteredApplications" "${PRODUCTNAME}"
  ReadRegStr $R1 HKCU "Software\Classes\Applications\kaze.exe" "FriendlyAppName"
  ${If} $R1 == "${PRODUCTNAME}"
    DeleteRegKey HKCU "Software\Classes\Applications\kaze.exe"
  ${EndIf}
  Pop $R1
  Pop $R0
!macroend
