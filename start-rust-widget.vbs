' Zero-flash launcher for the Native Rust AI Usage Taskbar Widget
Set fso = CreateObject("Scripting.FileSystemObject")
Set sh  = CreateObject("WScript.Shell")

here = fso.GetParentFolderName(WScript.ScriptFullName)
exe  = fso.BuildPath(here, "target\release\ai-usage-widget.exe")

If Not fso.FileExists(exe) Then
    MsgBox "Release binary not found at:" & vbCrLf & exe & vbCrLf & vbCrLf & "Run .\rust\build.ps1 first.", 48, "AI Usage Widget (Rust)"
    WScript.Quit 1
End If

sh.Run """" & exe & """", 0, False
