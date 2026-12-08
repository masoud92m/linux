using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;
using Microsoft.Win32;

namespace AntigravityAccountInstaller
{
    internal static class SetupProgram
    {
        [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        private static extern IntPtr SendMessageTimeout(
            IntPtr hWnd,
            uint msg,
            UIntPtr wParam,
            string lParam,
            uint fuFlags,
            uint uTimeout,
            out UIntPtr lpdwResult);

        [STAThread]
        public static int Main(string[] args)
        {
            bool silent = false;
            bool uninstall = false;
            for (int i = 0; i < args.Length; i++)
            {
                string a = args[i].ToLowerInvariant();
                if (a == "--silent" || a == "/s" || a == "-s" || a == "/quiet")
                    silent = true;
                else if (a == "--uninstall" || a == "/uninstall")
                    uninstall = true;
            }

            if (!silent)
            {
                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
            }

            string installDir = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "agy-acc");
            string backupDir = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "agy-accounts");
            string desktopDir = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
            string startMenuDir = Environment.GetFolderPath(Environment.SpecialFolder.Programs);

            if (uninstall)
            {
                string installedExe = Path.Combine(installDir, "agy-acc.exe");
                if (File.Exists(installedExe))
                {
                    ProcessStartInfo psi = new ProcessStartInfo(installedExe, "uninstall -y");
                    psi.UseShellExecute = false;
                    psi.CreateNoWindow = true;
                    Process p = Process.Start(psi);
                    if (p != null) p.WaitForExit(5000);
                }
                if (!silent)
                {
                    MessageBox.Show(
                        "agy-acc has been uninstalled.\n(Saved account backups in %LOCALAPPDATA%\\agy-accounts were kept.)",
                        "agy-acc Uninstaller",
                        MessageBoxButtons.OK,
                        MessageBoxIcon.Information);
                }
                return 0;
            }

            try
            {
                Directory.CreateDirectory(installDir);
                Directory.CreateDirectory(backupDir);

                string exeDest = Path.Combine(installDir, "agy-acc.exe");
                string icoDest = Path.Combine(installDir, "agy-acc.ico");
                string ps1Dest = Path.Combine(installDir, "agy-acc-launcher.ps1");
                string uninstCmd = Path.Combine(installDir, "uninstall.cmd");

                ExtractResource("agy-acc.exe", exeDest);
                ExtractResource("agy-acc.ico", icoDest);
                ExtractResource("agy-acc-launcher.ps1", ps1Dest);
                File.WriteAllText(uninstCmd, "@echo off\r\n\"%~dp0agy-acc.exe\" uninstall %*\r\n", Encoding.ASCII);

                AddToUserPath(installDir);
                SetupPowerShellProfileIfSafe(ps1Dest);

                string psExe = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.System),
                    @"WindowsPowerShell\v1.0\powershell.exe");
                if (!File.Exists(psExe))
                    psExe = "powershell.exe";

                string psArgs = string.Format("-NoLogo -NoExit -ExecutionPolicy Bypass -File \"{0}\"", ps1Dest);
                string userHome = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);

                string desktopShortcut = Path.Combine(desktopDir, "agy-acc.lnk");
                CreateShortcut(desktopShortcut, psExe, psArgs, userHome, icoDest + ",0", "Manage and switch Antigravity accounts (agy-acc)");

                if (!string.IsNullOrEmpty(startMenuDir) && Directory.Exists(startMenuDir))
                {
                    string startShortcut = Path.Combine(startMenuDir, "agy-acc.lnk");
                    CreateShortcut(startShortcut, psExe, psArgs, userHome, icoDest + ",0", "Manage and switch Antigravity accounts (agy-acc)");
                }

                RegisterUninstallEntry(installDir, exeDest, icoDest);
                BroadcastEnvChange();

                if (!silent)
                {
                    string summary =
                        "Antigravity Account Manager (agy-acc) installed successfully!\n\n" +
                        "• Installed to: " + installDir + "\n" +
                        "• Desktop shortcut created: agy-acc\n" +
                        "• Command 'agy-acc' added to Windows PATH\n\n" +
                        "Launch agy-acc in PowerShell now?";

                    DialogResult ans = MessageBox.Show(
                        summary,
                        "agy-acc Installer",
                        MessageBoxButtons.YesNo,
                        MessageBoxIcon.Information,
                        MessageBoxDefaultButton.Button1);

                    if (ans == DialogResult.Yes)
                    {
                        ProcessStartInfo psi = new ProcessStartInfo(psExe, psArgs);
                        psi.WorkingDirectory = userHome;
                        psi.UseShellExecute = true;
                        Process.Start(psi);
                    }
                }
                return 0;
            }
            catch (Exception ex)
            {
                if (!silent)
                {
                    MessageBox.Show(
                        "Installation failed:\n\n" + ex.Message,
                        "agy-acc Installer Error",
                        MessageBoxButtons.OK,
                        MessageBoxIcon.Error);
                }
                else
                {
                    Console.Error.WriteLine("Installation failed: " + ex);
                }
                return 1;
            }
        }

        private static void ExtractResource(string resName, string destPath)
        {
            Assembly asm = Assembly.GetExecutingAssembly();
            using (Stream s = asm.GetManifestResourceStream(resName))
            {
                if (s == null)
                    throw new InvalidOperationException("Missing embedded resource: " + resName);

                string tmp = destPath + ".tmp";
                using (FileStream fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None))
                {
                    s.CopyTo(fs);
                }
                if (File.Exists(destPath))
                {
                    try { File.Delete(destPath); }
                    catch
                    {
                        // If agy-acc.exe is currently open, move old binary aside first
                        string old = destPath + ".old";
                        try { if (File.Exists(old)) File.Delete(old); } catch { }
                        File.Move(destPath, old);
                    }
                }
                File.Move(tmp, destPath);
            }
        }

        private static void AddToUserPath(string installDir)
        {
            string current = Environment.GetEnvironmentVariable("Path", EnvironmentVariableTarget.User) ?? "";
            string[] parts = current.Split(new char[] { ';' }, StringSplitOptions.RemoveEmptyEntries);
            for (int i = 0; i < parts.Length; i++)
            {
                if (string.Equals(parts[i].TrimEnd('\\'), installDir.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase))
                    return;
            }
            string updated = string.IsNullOrEmpty(current)
                ? installDir
                : current.TrimEnd(';') + ";" + installDir;
            Environment.SetEnvironmentVariable("Path", updated, EnvironmentVariableTarget.User);
        }

        private static void SetupPowerShellProfileIfSafe(string launcherPs1)
        {
            // Only hook into an ALREADY existing PowerShell profile so we never trigger
            // Restricted ExecutionPolicy warnings on fresh Windows machines.
            try
            {
                string docs = Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments);
                string[] profiles = new string[]
                {
                    Path.Combine(docs, @"WindowsPowerShell\Microsoft.PowerShell_profile.ps1"),
                    Path.Combine(docs, @"PowerShell\Microsoft.PowerShell_profile.ps1")
                };

                string marker = "# >>> agy-acc completion >>>";
                string snippet =
                    "\r\n" + marker + "\r\n" +
                    "if (Get-Command Register-ArgumentCompleter -ErrorAction SilentlyContinue) {\r\n" +
                    "    Register-ArgumentCompleter -Native -CommandName @('agy-acc','agy-acc.exe') -ScriptBlock {\r\n" +
                    "        param($w,$ast,$p)\r\n" +
                    "        $t = @($ast.CommandElements | ForEach-Object { $_.ToString() } | Select-Object -Skip 1 | Where-Object { $_ -notlike '-*' })\r\n" +
                    "        if ($w -like '-*') { @('-y','--yes') | Where-Object { $_ -like \"$w*\" } | ForEach-Object { [System.Management.Automation.CompletionResult]::new($_,$_,'ParameterName',$_) }; return }\r\n" +
                    "        if ($t.Count -eq 0 -or ($t.Count -eq 1 -and $t[0] -eq $w)) { @('status','ls','backup','new','logout','switch','use','export','restore','rename','delete','uninstall','help') | Where-Object { $_ -like \"$w*\" } | ForEach-Object { [System.Management.Automation.CompletionResult]::new($_,$_,'ParameterValue',$_) }; return }\r\n" +
                    "        if ($t[0] -in @('switch','use','sw','delete','rm','remove','rename','mv')) { $r = Join-Path $env:LOCALAPPDATA 'agy-accounts'; if (Test-Path $r) { Get-ChildItem $r -Directory | Where-Object { $_.Name -like \"$w*\" } | ForEach-Object { $n=$_.Name; $q=if($n -match '\\s'){\"'$n'\"}else{$n}; [System.Management.Automation.CompletionResult]::new($q,$n,'ParameterValue',$n) } } }\r\n" +
                    "    }\r\n" +
                    "}\r\n" +
                    "# <<< agy-acc completion <<<\r\n";

                for (int i = 0; i < profiles.Length; i++)
                {
                    if (File.Exists(profiles[i]))
                    {
                        string content = File.ReadAllText(profiles[i], Encoding.UTF8);
                        if (content.IndexOf(marker, StringComparison.Ordinal) < 0)
                            File.AppendAllText(profiles[i], snippet, new UTF8Encoding(true));
                    }
                }
            }
            catch { }
        }

        private static void CreateShortcut(
            string shortcutPath,
            string targetPath,
            string arguments,
            string workingDirectory,
            string iconLocation,
            string description)
        {
            Type shellType = Type.GetTypeFromProgID("WScript.Shell");
            if (shellType == null)
                throw new InvalidOperationException("WScript.Shell COM component is unavailable.");

            object shell = Activator.CreateInstance(shellType);
            try
            {
                object shortcut = shellType.InvokeMember(
                    "CreateShortcut",
                    BindingFlags.InvokeMethod,
                    null,
                    shell,
                    new object[] { shortcutPath });
                try
                {
                    Type scType = shortcut.GetType();
                    scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, shortcut, new object[] { targetPath });
                    scType.InvokeMember("Arguments", BindingFlags.SetProperty, null, shortcut, new object[] { arguments });
                    scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, shortcut, new object[] { workingDirectory });
                    scType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, shortcut, new object[] { iconLocation });
                    scType.InvokeMember("Description", BindingFlags.SetProperty, null, shortcut, new object[] { description });
                    scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
                }
                finally
                {
                    if (Marshal.IsComObject(shortcut))
                        Marshal.FinalReleaseComObject(shortcut);
                }
            }
            finally
            {
                if (Marshal.IsComObject(shell))
                    Marshal.FinalReleaseComObject(shell);
            }
        }

        private static void RegisterUninstallEntry(string installDir, string exePath, string icoPath)
        {
            try
            {
                using (RegistryKey key = Registry.CurrentUser.CreateSubKey(@"Software\Microsoft\Windows\CurrentVersion\Uninstall\agy-acc"))
                {
                    if (key != null)
                    {
                        key.SetValue("DisplayName", "Antigravity Account Manager (agy-acc)");
                        key.SetValue("DisplayVersion", "1.0.0");
                        key.SetValue("Publisher", "agy-acc");
                        key.SetValue("DisplayIcon", icoPath);
                        key.SetValue("InstallLocation", installDir);
                        key.SetValue("UninstallString", "\"" + exePath + "\" uninstall");
                        key.SetValue("QuietUninstallString", "\"" + exePath + "\" uninstall -y");
                        key.SetValue("NoModify", 1, RegistryValueKind.DWord);
                        key.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                    }
                }
            }
            catch { }
        }

        private static void BroadcastEnvChange()
        {
            UIntPtr result;
            SendMessageTimeout(new IntPtr(0xffff), 0x001A, UIntPtr.Zero, "Environment", 0x0002, 2000, out result);
        }
    }
}
