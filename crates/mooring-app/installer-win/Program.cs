// 安装器入口。
//
// 一个单文件 exe：界面是 WPF，载荷是内嵌的 Mooring.exe。默认走向导；
// 装到安装目录的那一份用 --uninstall 启动时直接进卸载向导。
//
// 开关约定：本程序自己的开关用 --word，便于将来把别的参数原样传下去而不撞车。

using System;
using System.Diagnostics;
using System.IO;
using System.Windows;

namespace Mooring.Setup
{
    internal static class Program
    {
        [STAThread]
        private static int Main(string[] args)
        {
            string version = BuildInfo.Version;
            bool uninstall = HasFlag(args, "--uninstall");
            bool relocated = HasFlag(args, "--relocated");
            bool silent = HasFlag(args, "--silent") || HasFlag(args, "/S");

            if (HasFlag(args, "--version"))
            {
                Console.WriteLine("Mooring Setup " + version);
                return 0;
            }
            if (HasFlag(args, "--help"))
            {
                Console.WriteLine("Mooring Setup " + version);
                Console.WriteLine("  默认           打开安装向导");
                Console.WriteLine("  --uninstall    打开卸载向导");
                Console.WriteLine("  --silent       不显示界面，按默认选项安装/卸载");
                Console.WriteLine("  --preview P    预览某一页（welcome / progress / done / failed / cancelled）");
                Console.WriteLine("  --screenshot F 把窗口渲染成 PNG 后退出，不安装任何东西");
                return 0;
            }

            // 安装目录里的那一份删不掉自己所在的目录，卸载交给 %TEMP% 的副本。
            // 静默模式同样要走这一步，否则从安装目录里静默卸载会直接失败。
            if (uninstall && !relocated &&
                InstallerCore.IsInstalledCopy(InstallerCore.SelfPath(), InstallerCore.InstalledDir))
            {
                int code;
                if (InstallerCore.RelaunchFromTemp(InstallerCore.SelfPath(), args, silent, out code)) return code;
            }

            if (silent)
            {
                int silentCode = RunSilent(version, uninstall);
                if (relocated) InstallerCore.ScheduleSelfDelete(InstallerCore.SelfPath());
                return silentCode;
            }

            // --screenshot：把窗口渲染成文件，不显示、也不安装。截屏依赖桌面上没有别的窗口，
            // 构建检查给不了这个保证，所以直接渲染视觉树。
            if (HasFlag(args, "--screenshot")) return RenderScreenshot(args, version, uninstall, relocated);

            try
            {
                Application application = new Application { ShutdownMode = ShutdownMode.OnMainWindowClose };
                SetupWindow window = new SetupWindow(version, uninstall, ReadArg(args, "--preview"), relocated);
                application.Run(window);
                if (relocated) InstallerCore.ScheduleSelfDelete(InstallerCore.SelfPath());
                return window.ExitCode;
            }
            catch (Exception ex)
            {
                // 图形安装器崩了没地方打印：在 %TEMP% 留一份线索，用退出码表示失败。
                LogCrash(ex);
                return 1;
            }
        }

        private static int RenderScreenshot(string[] args, string version, bool uninstall, bool relocated)
        {
            string path = ReadArg(args, "--screenshot");
            if (string.IsNullOrEmpty(path)) path = Path.Combine(Path.GetTempPath(), "Mooring-Setup-preview.png");

            try
            {
                Application application = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
                SetupWindow window = new SetupWindow(version, uninstall, ReadArg(args, "--preview"), relocated);
                window.ContentRendered += (sender, e) =>
                {
                    window.SaveScreenshot(path);
                    Console.WriteLine("saved " + path);
                    application.Shutdown();
                };
                application.Run(window);
                return 0;
            }
            catch (Exception ex)
            {
                Console.WriteLine("screenshot failed: " + ex.GetType().Name + ": " + ex.Message);
                LogCrash(ex);
                return 1;
            }
        }

        /// <summary>无界面路径：脚本化安装与"应用和功能"里的静默卸载都走这里。</summary>
        private static int RunSilent(string version, bool uninstall)
        {
            InstallerCore core = new InstallerCore(version);
            string root = null;
            try
            {
                root = core.ExtractPayload();
                string dir = uninstall ? InstallerCore.InstalledDir : InstallerCore.DefaultInstallDir;
                InstallResult result = uninstall
                    ? core.Uninstall(root, dir, true)
                    : core.Install(root, dir, false, true);
                if (!result.Succeeded)
                {
                    WriteSilentLog(core.LogText, result.Error);
                    return 1;
                }
                return 0;
            }
            catch (Exception ex)
            {
                WriteSilentLog(core.LogText, ex.GetType().Name + ": " + ex.Message);
                return 1;
            }
            finally
            {
                if (root != null) core.TryDeletePayload(root);
            }
        }

        private static void WriteSilentLog(string log, string error)
        {
            try
            {
                string path = Path.Combine(Path.GetTempPath(), "Mooring-setup-error.txt");
                File.WriteAllText(path, error + Environment.NewLine + Environment.NewLine + log);
            }
            catch (Exception)
            {
                // 连日志都写不进去时只能靠退出码。
            }
        }

        private static void LogCrash(Exception ex)
        {
            try
            {
                string path = Path.Combine(Path.GetTempPath(), "Mooring-setup-crash.txt");
                File.WriteAllText(path, ex.ToString());
            }
            catch (Exception)
            {
                // 同上。
            }
        }

        private static bool HasFlag(string[] args, string flag)
        {
            foreach (string arg in args)
            {
                if (string.Equals(arg, flag, StringComparison.OrdinalIgnoreCase)) return true;
            }
            return false;
        }

        private static string ReadArg(string[] args, string name)
        {
            for (int i = 0; i < args.Length - 1; i++)
            {
                if (string.Equals(args[i], name, StringComparison.OrdinalIgnoreCase)) return args[i + 1];
            }
            return null;
        }
    }
}
