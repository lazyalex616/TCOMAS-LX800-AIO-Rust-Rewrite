!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "LumaArc: checking Windows service"
  ExecWait '"$INSTDIR\engine\LumaArc.exe" --service-sync' $0
  StrCmp $0 0 +2
    DetailPrint "LumaArc: service update pending. Retry in Service."
!macroend
