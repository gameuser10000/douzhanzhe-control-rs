Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
Set wmi = GetObject("winmgmts:\\.\root\cimv2")

projDir = fso.GetParentFolderName(fso.GetParentFolderName(WScript.ScriptFullName))
daemonExe = projDir & "\target\release\dz-daemon.exe"
uiExe = projDir & "\target\release\dz-ui.exe"

shell.CurrentDirectory = projDir

' 如果 dz-daemon 未运行，静默后台启动（0 = 隐藏窗口，False = 不阻塞）
Set procs = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE Name = 'dz-daemon.exe'")
If procs.Count = 0 Then
    shell.Run """" & daemonExe & """", 0, False
    WScript.Sleep 400
End If

' 启动 Tauri v2 桌面界面
shell.Run """" & uiExe & """", 1, False
