param([Parameter(Mandatory)][int]$AppId, [Parameter(Mandatory)][string]$Target)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class ReportDialog {
    public delegate bool Visit(IntPtr window, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumWindows(Visit visit, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, Visit visit, IntPtr context);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32.dll")] private static extern int GetDlgCtrlID(IntPtr window);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder text, int count);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr wParam, string text, uint flags, uint ms, out IntPtr result);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    private static string ClassOf(IntPtr window) {
        var text = new StringBuilder(128);
        GetClassName(window, text, text.Capacity);
        return text.ToString();
    }
    public static bool Save(uint appId, string target) {
        bool submitted = false;
        EnumWindows((dialog, unused) => {
            uint owner;
            GetWindowThreadProcessId(dialog, out owner);
            if (owner != appId || ClassOf(dialog) != "#32770") return true;
            IntPtr name = IntPtr.Zero, save = IntPtr.Zero;
            EnumChildWindows(dialog, (control, unused2) => {
                int id = GetDlgCtrlID(control);
                if (id == 1001 && ClassOf(control) == "Edit") name = control;
                if (id == 1 && ClassOf(control) == "Button") save = control;
                return name == IntPtr.Zero || save == IntPtr.Zero;
            }, IntPtr.Zero);
            if (name == IntPtr.Zero || save == IntPtr.Zero) return true;
            IntPtr accepted;
            if (SendMessageTimeout(name, 0x000C, IntPtr.Zero, target, 2, 1500, out accepted) != IntPtr.Zero && accepted != IntPtr.Zero)
                submitted = PostMessage(dialog, 0x0111, new IntPtr(1), save);
            return !submitted;
        }, IntPtr.Zero);
        return submitted;
    }
}
'@
$until = (Get-Date).AddSeconds(10)
do {
    if ([ReportDialog]::Save($AppId, $Target)) { exit 0 }
    Start-Sleep -Milliseconds 150
} while ((Get-Date) -lt $until)
throw '应用的 Windows 保存对话框未出现或没有可访问的文件名与保存按钮。'
