; Win7 安装包：系统没有 WebView2 时静默安装随包附带的 109 版，随后删除安装程序。
!macro NSIS_HOOK_POSTINSTALL
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    ReadRegStr $0 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    DetailPrint "Installing WebView2 109..."
    ExecWait '"$INSTDIR\WebView2-109-x64.exe" /silent /install' $1
    ${If} $1 != 0
      MessageBox MB_ICONEXCLAMATION|MB_OK "WebView2 109: error $1$\n$INSTDIR\WebView2-109-x64.exe" /SD IDOK
      Goto webview2_done
    ${EndIf}
  ${EndIf}
  Delete "$INSTDIR\WebView2-109-x64.exe"
  webview2_done:
!macroend
