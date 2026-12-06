; Fonix installer: show every step and warn about the install time.
!macro customHeader
  ShowInstDetails show
  ShowUninstDetails show
!macroend

!macro customInit
  MessageBox MB_OK|MB_ICONINFORMATION "Fonix will now install its AI engine, voice and computer-control runtimes.$\r$\n$\r$\nThis takes about 10 to 12 minutes. Please keep this window open and do not turn off your PC."
!macroend

!macro customInstall
  DetailPrint "Fonix: all components installed."
  DetailPrint "Creating shortcuts and registering the fonix:// protocol..."
!macroend
