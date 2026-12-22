// 安装与卸载的实际动作。窗口只管画，动系统的部分都在这里。
//
// 为什么带一个自带的卸载入口：安装目录里的 MooringSetup.exe 删不掉自己所在的目录，
// 所以真卸载时先把自己复制到 %TEMP% 再以 --uninstall --relocated 重新起一次，
// 让那份副本去删。这是 Windows 上唯一稳的做法，不需要额外的卸载器工程。

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32;

namespace Mooring.Setup
{
    internal sealed class InstallResult
    {
        public bool Succeeded;
        public string Error = string.Empty;
        public bool ShowLog = true;

        public static InstallResult Ok()
        {
            return new InstallResult { Succeeded = true };
        }

        public static InstallResult Failure(string error, bool showLog = true)
        {
            return new InstallResult { Succeeded = false, Error = error, ShowLog = showLog };
        }
    }

    internal sealed class InstallerCore
    {
        private const string PayloadResource = "payload.Mooring.exe.gz";
        private const string RcloneResource = "payload.rclone.exe.gz";
        private const string LicenseResource = "rclone-LICENSE.txt";
        private const string AppExeName = "Mooring.exe";
        private const string RcloneExeName = "rclone.exe";
        private const string LicenseName = "rclone-LICENSE.txt";
        private const string SetupExeName = "MooringSetup.exe";
        private const string UninstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\Mooring";
        private const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
        private const string RunValue = "Mooring";
        // WebView2 运行时在注册表里的客户端 GUID，存在即视为装过。
        private const string WebViewClient = @"{F1E7E4D6-0B4C-4C9C-9E4F-1C6C7D8D5A55}";

        private readonly StringBuilder _log = new StringBuilder();
        private readonly string _version;

        public InstallerCore(string version)
        {
            _version = version;
        }

        /// <summary>进度页左边那句"正在做什么"。由窗口订阅。</summary>
        public Action<string> OnStatus { get; set; }

        /// <summary>日志框里的每一行。由窗口订阅。</summary>
        public Action<string> OnLog { get; set; }

        public string LogText
        {
            get { lock (_log) { return _log.ToString(); } }
        }

        // ---- 路径 ----------------------------------------------------------------------

        public static string LocalAppData
        {
            get { return Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData); }
        }

        public static string RoamingAppData
        {
            get { return Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData); }
        }

        /// <summary>程序装在这里。用户目录下，不需要管理员。</summary>
        public static string DefaultInstallDir
        {
            get { return Path.Combine(LocalAppData, "Mooring"); }
        }

        /// <summary>设置与意图表放在这里，与程序分开放：卸载时"保留我的设置"才说得通。</summary>
        public static string SettingsDir
        {
            get { return Path.Combine(RoamingAppData, "Mooring"); }
        }

        /// <summary>卸载时的安装目录以注册表为准，用户改过位置也找得到。</summary>
        public static string InstalledDir
        {
            get
            {
                try
                {
                    using (RegistryKey key = Registry.CurrentUser.OpenSubKey(UninstallKey))
                    {
                        if (key != null)
                        {
                            string dir = key.GetValue("InstallLocation") as string;
                            if (!string.IsNullOrEmpty(dir)) return dir;
                        }
                    }
                }
                catch (Exception)
                {
                    // 注册表读不到就退回默认位置，下面还会按存在与否判断。
                }
                return DefaultInstallDir;
            }
        }

        public static string SelfPath()
        {
            return Process.GetCurrentProcess().MainModule.FileName;
        }

        public static bool IsInstalledCopy(string selfPath, string installDir)
        {
            try
            {
                return string.Equals(Path.GetDirectoryName(selfPath), installDir,
                                     StringComparison.OrdinalIgnoreCase);
            }
            catch (Exception)
            {
                return false;
            }
        }

        // ---- 日志 ----------------------------------------------------------------------

        public void Note(string line)
        {
            string text = line ?? string.Empty;
            lock (_log) { _log.AppendLine(text); }
            if (OnLog != null) OnLog(text);
        }

        private void Stage(string text)
        {
            Note("== " + text);
            if (OnStatus != null) OnStatus(text);
        }

        // ---- 载荷 ----------------------------------------------------------------------

        /// <summary>把内嵌的 Mooring.exe 解到临时目录。装完或卸载完要删掉。</summary>
        public string ExtractPayload()
        {
            string root = Path.Combine(Path.GetTempPath(), "MooringSetup-" + Guid.NewGuid().ToString("N").Substring(0, 8));
            Directory.CreateDirectory(root);
            string target = Path.Combine(root, AppExeName);

            Assembly assembly = Assembly.GetExecutingAssembly();
            using (Stream stream = assembly.GetManifestResourceStream(PayloadResource))
            {
                if (stream == null) throw new InvalidOperationException("安装包里没有找到 Mooring.exe");
                // 载荷是 gzip 过的：内嵌不压缩会让程序把安装包整体顶大。
                using (System.IO.Compression.GZipStream gzip = new System.IO.Compression.GZipStream(
                           stream, System.IO.Compression.CompressionMode.Decompress))
                using (FileStream file = File.Create(target))
                {
                    gzip.CopyTo(file);
                }
            }

            string rclone = Path.Combine(root, RcloneExeName);
            using (Stream stream = assembly.GetManifestResourceStream(RcloneResource))
            {
                if (stream == null) throw new InvalidOperationException("安装包里没有找到 rclone.exe");
                using (System.IO.Compression.GZipStream gzip = new System.IO.Compression.GZipStream(
                           stream, System.IO.Compression.CompressionMode.Decompress))
                using (FileStream file = File.Create(rclone))
                {
                    gzip.CopyTo(file);
                }
            }
            string license = Path.Combine(root, LicenseName);
            using (Stream stream = assembly.GetManifestResourceStream(LicenseResource))
            {
                if (stream != null)
                {
                    using (FileStream file = File.Create(license))
                    {
                        stream.CopyTo(file);
                    }
                }
            }

            Note("  解开安装包：" + target + "（" + new FileInfo(target).Length / 1024 + " KB）");
            Note("  解开引擎：" + rclone + "（" + new FileInfo(rclone).Length / 1024 + " KB）");
            return root;
        }

        public void TryDeletePayload(string root)
        {
            try
            {
                if (!string.IsNullOrEmpty(root) && Directory.Exists(root)) Directory.Delete(root, true);
            }
            catch (Exception)
            {
                // 临时目录删不掉不影响安装结果，系统迟早会清。
            }
        }

        // ---- 环境检查 ------------------------------------------------------------------

        /// <summary>WebView2 运行时。没有它窗口起不来，装完就是一块打不开的图标。</summary>
        public string WebView2Version()
        {
            string[] roots = { @"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\", @"SOFTWARE\Microsoft\EdgeUpdate\Clients\" };
            RegistryHive[] hives = { RegistryHive.LocalMachine, RegistryHive.CurrentUser };
            foreach (RegistryHive hive in hives)
            {
                foreach (string prefix in roots)
                {
                    try
                    {
                        using (RegistryKey baseKey = RegistryKey.OpenBaseKey(hive, RegistryView.Default))
                        using (RegistryKey key = baseKey.OpenSubKey(prefix + WebViewClient))
                        {
                            if (key == null) continue;
                            string pv = key.GetValue("pv") as string;
                            if (!string.IsNullOrEmpty(pv)) return pv;
                        }
                    }
                    catch (Exception)
                    {
                        // 权限或视图不对：换下一个组合继续找。
                    }
                }
            }

            string folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86),
                                         "Microsoft", "EdgeWebView", "Application");
            if (Directory.Exists(folder)) return "已安装（版本未知）";
            return null;
        }

        private static string WindowsVersion()
        {
            try
            {
                return Environment.OSVersion.Version.ToString();
            }
            catch (Exception)
            {
                return "未知";
            }
        }

        // ---- 进程 ----------------------------------------------------------------------

        private int StopRunning(string[] names)
        {
            int stopped = 0;
            foreach (string name in names)
            {
                foreach (Process process in Process.GetProcessesByName(name))
                {
                    try
                    {
                        int pid = process.Id;
                        process.Kill();
                        process.WaitForExit(4000);
                        Note("  已结束 " + name + "（pid " + pid + "）");
                        stopped++;
                    }
                    catch (Exception ex)
                    {
                        Note("  结束 " + name + " 失败：" + ex.Message);
                    }
                    finally
                    {
                        process.Dispose();
                    }
                }
            }
            return stopped;
        }

        // ---- 快捷方式 ------------------------------------------------------------------

        /// <summary>通过 WScript.Shell 生成 .lnk，避免为一次创建引入 Interop 程序集。</summary>
        private static void CreateShortcut(string linkPath, string target, string workDir, string description)
        {
            // 先删再建：覆盖同名 .lnk 时资源管理器会沿用旧的图标缓存，装完还显示上一版的图。
            try
            {
                if (File.Exists(linkPath)) File.Delete(linkPath);
            }
            catch (Exception)
            {
                // 删不掉就让下面的 Save 覆盖，图标问题的兜底在 NotifyShell。
            }
            Type shellType = Type.GetTypeFromProgID("WScript.Shell");
            if (shellType == null) throw new InvalidOperationException("WScript.Shell 不可用");
            object shell = Activator.CreateInstance(shellType);
            object shortcut = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell,
                                                     new object[] { linkPath });
            Type type = shortcut.GetType();
            type.InvokeMember("TargetPath", BindingFlags.SetProperty, null, shortcut, new object[] { target });
            type.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, shortcut, new object[] { workDir });
            type.InvokeMember("Description", BindingFlags.SetProperty, null, shortcut, new object[] { description });
            type.InvokeMember("IconLocation", BindingFlags.SetProperty, null, shortcut, new object[] { target + ",0" });
            type.InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
        }

        // 资源管理器按路径缓存图标：换掉 exe 之后不广播，桌面与开始菜单会继续画上一版的图。
        // SHCNE_ASSOCCHANGED 是唯一不需要重启 explorer 就能让它重读图标的通知。
        private const int SHCNE_ASSOCCHANGED = 0x08000000;
        private const uint SHCNF_IDLIST = 0x0000;

        [DllImport("shell32.dll", CharSet = CharSet.Auto)]
        private static extern void SHChangeNotify(int eventId, uint flags, IntPtr item1, IntPtr item2);

        private static void NotifyShell()
        {
            try
            {
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, IntPtr.Zero, IntPtr.Zero);
            }
            catch (Exception)
            {
                // 通知失败不影响安装结果：图标最迟在下次登录时刷新。
            }
        }

        private static string StartMenuLink
        {
            get
            {
                return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "Mooring.lnk");
            }
        }

        private static string DesktopLink
        {
            get
            {
                return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "Mooring.lnk");
            }
        }

        // ---- 安装 ----------------------------------------------------------------------

        public InstallResult Install(string payloadRoot, string installDir, bool startApp, bool desktopShortcut)
        {
            Stage("检查系统");
            Note("  Windows " + WindowsVersion());
            string webView = WebView2Version();
            if (string.IsNullOrEmpty(webView))
            {
                return InstallResult.Failure(
                    "这台电脑没有 WebView2 运行时，Mooring 的界面起不来。\r\n" +
                    "请先安装 Microsoft Edge WebView2 运行时，再点「重新安装」。", false);
            }
            Note("  WebView2 运行时 " + webView);

            Stage("结束正在运行的 Mooring");
            int stopped = StopRunning(new[] { "Mooring", "mooring-app" });
            if (stopped == 0) Note("  没有运行中的进程");

            Stage("复制文件");
            Directory.CreateDirectory(installDir);
            string payloadExe = Path.Combine(payloadRoot, AppExeName);
            string targetExe = Path.Combine(installDir, AppExeName);
            File.Copy(payloadExe, targetExe, true);
            Note("  " + AppExeName + "（" + new FileInfo(targetExe).Length / 1024 + " KB）");
            string payloadRclone = Path.Combine(payloadRoot, RcloneExeName);
            if (!File.Exists(payloadRclone)) return InstallResult.Failure("安装包里没有找到 rclone.exe", false);
            string targetRclone = Path.Combine(installDir, RcloneExeName);
            File.Copy(payloadRclone, targetRclone, true);
            Note("  " + RcloneExeName + "（" + new FileInfo(targetRclone).Length / 1024 + " KB）");
            string payloadLicense = Path.Combine(payloadRoot, LicenseName);
            if (File.Exists(payloadLicense))
            {
                File.Copy(payloadLicense, Path.Combine(installDir, LicenseName), true);
            }

            // 卸载入口就是安装包自己：装一份到安装目录，注册表指向它。
            string setupCopy = Path.Combine(installDir, SetupExeName);
            if (!string.Equals(SelfPath(), setupCopy, StringComparison.OrdinalIgnoreCase))
            {
                File.Copy(SelfPath(), setupCopy, true);
                Note("  " + SetupExeName + "（卸载入口，" + new FileInfo(setupCopy).Length / 1024 + " KB）");
            }

            Stage("创建快捷方式");
            CreateShortcut(StartMenuLink, targetExe, installDir, "Mooring");
            Note("  开始菜单：" + StartMenuLink);
            if (desktopShortcut)
            {
                CreateShortcut(DesktopLink, targetExe, installDir, "Mooring");
                Note("  桌面：" + DesktopLink);
            }

            Stage("注册卸载信息");
            using (RegistryKey key = Registry.CurrentUser.CreateSubKey(UninstallKey))
            {
                if (key == null) return InstallResult.Failure("写不进卸载注册表项");
                key.SetValue("DisplayName", "Mooring");
                key.SetValue("DisplayVersion", _version);
                key.SetValue("Publisher", "Mooring");
                key.SetValue("DisplayIcon", targetExe);
                key.SetValue("InstallLocation", installDir);
                key.SetValue("UninstallString", "\"" + setupCopy + "\" --uninstall");
                key.SetValue("QuietUninstallString", "\"" + setupCopy + "\" --uninstall --silent");
                key.SetValue("NoModify", 1, RegistryValueKind.DWord);
                key.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                try
                {
                    long size = new FileInfo(targetExe).Length / 1024;
                    key.SetValue("EstimatedSize", (int)size, RegistryValueKind.DWord);
                }
                catch (Exception)
                {
                    // 估算是给"应用和功能"看的大小，估不出来不影响卸载。
                }
            }
            Note("  HKCU\\" + UninstallKey);

            if (startApp)
            {
                Stage("启动 Mooring");
                try
                {
                    Process.Start(new ProcessStartInfo(targetExe) { WorkingDirectory = installDir });
                    Note("  已启动");
                }
                catch (Exception ex)
                {
                    Note("  启动失败：" + ex.Message);
                }
            }

            Stage("完成");
            NotifyShell();
            return InstallResult.Ok();
        }

        // ---- 卸载 ----------------------------------------------------------------------

        public InstallResult Uninstall(string payloadRoot, string installDir, bool keepSettings)
        {
            // 先判这件事，再动手：卸载器若还站在安装目录里，删到一半会把自己锁死，
            // 留下一个既没卸干净、又没法再卸的状态。
            if (IsInstalledCopy(SelfPath(), installDir))
            {
                Note("  卸载器仍在安装目录里，拒绝开始（应先由临时副本接管）");
                return InstallResult.Failure("卸载器没能脱离安装目录，请重新运行一次卸载");
            }

            Stage("结束正在运行的 Mooring");
            int stopped = StopRunning(new[] { "Mooring", "mooring-app" });
            if (stopped == 0) Note("  没有运行中的进程");

            Stage("删除快捷方式");
            foreach (string link in new[] { StartMenuLink, DesktopLink })
            {
                try
                {
                    if (File.Exists(link))
                    {
                        File.Delete(link);
                        Note("  " + link);
                    }
                }
                catch (Exception ex)
                {
                    Note("  删不掉 " + link + "：" + ex.Message);
                }
            }

            Stage("注销开机启动");
            try
            {
                using (RegistryKey run = Registry.CurrentUser.OpenSubKey(RunKey, true))
                {
                    if (run != null && run.GetValue(RunValue) != null)
                    {
                        run.DeleteValue(RunValue, false);
                        Note("  已移除 HKCU\\" + RunKey + "\\" + RunValue);
                    }
                }
            }
            catch (Exception ex)
            {
                Note("  移不开机启动：" + ex.Message);
            }

            Stage("删除安装文件");
            // 安装目录里那份卸载器此刻正被"启动它的那个进程"占着（静默模式下它还在等结果），
            // 删不掉也正常：跳过它，交给下面那条延时命令在两边都退出后收尾。
            string lockedSelf = Path.Combine(installDir, SetupExeName);
            foreach (string path in Directory.GetFileSystemEntries(installDir))
            {
                try
                {
                    if (string.Equals(path, lockedSelf, StringComparison.OrdinalIgnoreCase))
                    {
                        Note("  " + path + "（本进程占用，稍后删除）");
                        continue;
                    }
                    if (Directory.Exists(path)) Directory.Delete(path, true);
                    else File.Delete(path);
                    Note("  " + path);
                }
                catch (Exception ex)
                {
                    Note("  删不掉 " + path + "：" + ex.Message);
                }
            }

            try
            {
                if (Directory.Exists(installDir) && Directory.GetFileSystemEntries(installDir).Length == 0)
                {
                    Directory.Delete(installDir);
                    Note("  " + installDir);
                }
            }
            catch (Exception ex)
            {
                Note("  删不掉安装目录：" + ex.Message);
            }

            // 还剩东西就说明是那份被占用的卸载器：等两个进程都退出后再删它和目录。
            if (File.Exists(lockedSelf) || Directory.Exists(installDir))
            {
                ScheduleDeleteLater(lockedSelf, installDir);
                Note("  已安排稍后删除卸载器与安装目录");
            }

            Stage("删除注册表项");
            try
            {
                Registry.CurrentUser.DeleteSubKeyTree(UninstallKey, false);
                Note("  HKCU\\" + UninstallKey);
            }
            catch (Exception ex)
            {
                Note("  删不掉注册表项：" + ex.Message);
            }

            if (!keepSettings)
            {
                Stage("删除设置");
                try
                {
                    if (Directory.Exists(SettingsDir))
                    {
                        Directory.Delete(SettingsDir, true);
                        Note("  " + SettingsDir);
                    }
                }
                catch (Exception ex)
                {
                    Note("  删不掉设置目录：" + ex.Message);
                }
            }
            else
            {
                Note("  按选择保留设置：" + SettingsDir);
            }

            Stage("完成");
            NotifyShell();
            return InstallResult.Ok();
        }

        // ---- 自搬移 --------------------------------------------------------------------

        /// <summary>
        /// 把卸载器复制到 %TEMP% 并以 --uninstall --relocated 重新启动，成功接管返回 true。
        /// silent 为真时等它跑完并把退出码带回来（脚本化调用要真实结果），否则立刻返回。
        /// </summary>
        public static bool RelaunchFromTemp(string selfPath, string[] args, bool silent, out int exitCode)
        {
            exitCode = 0;
            string copy = Path.Combine(Path.GetTempPath(), "Mooring-uninstall-" + Guid.NewGuid().ToString("N").Substring(0, 8) + ".exe");
            try
            {
                File.Copy(selfPath, copy, true);
                ProcessStartInfo info = new ProcessStartInfo(copy) { UseShellExecute = false };
                StringBuilder line = new StringBuilder();
                foreach (string arg in args)
                {
                    if (string.Equals(arg, "--relocated", StringComparison.OrdinalIgnoreCase)) continue;
                    line.Append(arg).Append(' ');
                }
                line.Append("--relocated");
                info.Arguments = line.ToString();

                Process process = Process.Start(info);
                if (process == null) return false;
                if (silent)
                {
                    process.WaitForExit();
                    exitCode = process.ExitCode;
                }
                return true;
            }
            catch (Exception)
            {
                return false;
            }
        }

        /// <summary>卸载完成后删掉自己的临时副本：先等句柄释放，再删文件。</summary>
        public static void ScheduleSelfDelete(string path)
        {
            try
            {
                ProcessStartInfo info = new ProcessStartInfo("cmd.exe")
                {
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    Arguments = "/c ping 127.0.0.1 -n 3 >nul & del /f /q \"" + path + "\""
                };
                Process.Start(info);
            }
            catch (Exception)
            {
                // 删不掉就留在临时目录，系统会清。
            }
        }

        /// <summary>等占用解除后再删文件与空目录。用于卸载器自己与安装目录。</summary>
        private static void ScheduleDeleteLater(string file, string folder)
        {
            try
            {
                ProcessStartInfo info = new ProcessStartInfo("cmd.exe")
                {
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    Arguments = "/c ping 127.0.0.1 -n 4 >nul & del /f /q \"" + file + "\" & rmdir \"" + folder + "\""
                };
                Process.Start(info);
            }
            catch (Exception)
            {
                // 删不掉就留着，用户下次卸载会再走一遍。
            }
        }
    }
}
