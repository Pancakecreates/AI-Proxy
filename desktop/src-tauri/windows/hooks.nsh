!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $INSTDIR != ""
    RMDir /r "$INSTDIR\versions"
  ${EndIf}
!macroend
