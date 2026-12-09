// 安装器窗口。选项 → 进度 → 结果，三页，全部用产品自己的深色语言画。
//
// 窗口只管表现；动系统的部分都在 InstallerCore。页面按文件拆开（Shell / Welcome /
// Progress / Result / Cancel），这个文件放它们共享的状态、翻页和关闭守卫。

using System;
using System.Collections.Generic;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace Mooring.Setup
{
    internal sealed partial class SetupWindow : Window
    {
        private readonly string _version;
        private readonly bool _uninstall;
        private readonly InstallerCore _core;
        private readonly bool _relocated;

        private Grid _host;
        private System.Windows.Shapes.Rectangle _glow;

        private TextBox _installDirBox;

        private DarkCheckBox _startApp;
        private DarkCheckBox _desktopShortcut;
        private DarkCheckBox _keepSettings;

        private TextBlock _stageText;
        private ProgressBar _bar;
        private LogView _logBox;
        private LogView _resultLog;

        private bool _running;
        private bool _closed;
        private Button _closeButton;

        public int ExitCode { get; private set; }

        public SetupWindow(string version, bool uninstall, string preview = null, bool relocated = false)
        {
            _version = version;
            _uninstall = uninstall;
            _relocated = relocated;
            _core = new InstallerCore(version);

            Title = "Mooring";
            Width = 640;
            Height = 436;
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
            WindowStyle = WindowStyle.None;
            ResizeMode = ResizeMode.NoResize;
            AllowsTransparency = true;
            Background = Brushes.Transparent;
            SnapsToDevicePixels = true;
            FontFamily = new FontFamily("Segoe UI");

            Content = BuildShell();

            // --preview 只给界面检查用：渲染一页平时要真跑才会出现的界面，绝不碰系统。
            if (string.Equals(preview, "done", StringComparison.OrdinalIgnoreCase))
            {
                ShowPage(BuildResultPage(InstallerCore.DefaultInstallDir));
            }
            else if (string.Equals(preview, "failed", StringComparison.OrdinalIgnoreCase))
            {
                ShowPage(BuildFailurePage(
                    (_uninstall ? "卸载" : "安装") + "没有完成（步骤返回 1）\r\n下方是" +
                    (_uninstall ? "卸载" : "安装") + "过程的详细记录，可以据此反馈问题"));

                System.Text.StringBuilder sample = new System.Text.StringBuilder();
                for (int i = 1; i <= 20; i++)
                {
                    sample.AppendLine("  [" + i + "] 复制 Mooring.exe / MooringSetup.exe");
                }
                sample.AppendLine("  [20] 写不进 C:\\Users\\<user>\\AppData\\Local\\Mooring\\Mooring.exe" +
                                  "（文件正被另一个进程占用）");
                if (_resultLog != null) _resultLog.Reset(sample.ToString());
            }
            else if (string.Equals(preview, "cancelled", StringComparison.OrdinalIgnoreCase))
            {
                CancelWork();
            }
            else if (string.Equals(preview, "progress", StringComparison.OrdinalIgnoreCase))
            {
                ShowPage(BuildProgress());
                SetBusy(true);
                foreach (string stage in new[] { "检查系统", "结束正在运行的 Mooring", "复制文件",
                                                 "创建快捷方式", "注册卸载信息", "启动 Mooring" })
                {
                    _logBox.Append("== " + stage);
                }
                for (int i = 1; i <= 18; i++)
                {
                    _logBox.Append("  Mooring.exe（" + (2048 + i) + " KB）");
                }
            }
            else
            {
                ShowPage(BuildWelcome());
            }
        }

        private void ShowPage(UIElement page)
        {
            _host.Children.Clear();
            _host.Children.Add(page);
        }

        // ---- 截图（开发用） --------------------------------------------------------------

        /// <summary>
        /// 把整个窗口渲染成 PNG。截屏依赖"别的东西不在前面"，构建检查没法保证，
        /// 所以这里直接渲染视觉树。
        /// </summary>
        public void SaveScreenshot(string path)
        {
            UpdateLayout();

            FrameworkElement root = Content as FrameworkElement;
            if (root == null) return;

            int pixelWidth = Math.Max(1, (int)Math.Ceiling(root.ActualWidth));
            int pixelHeight = Math.Max(1, (int)Math.Ceiling(root.ActualHeight));

            RenderTargetBitmap bitmap = new RenderTargetBitmap(pixelWidth, pixelHeight, 96, 96, PixelFormats.Pbgra32);

            DrawingVisual backdrop = new DrawingVisual();
            using (DrawingContext context = backdrop.RenderOpen())
            {
                context.DrawRectangle(Theme.BgBaseBrush, null, new Rect(0, 0, root.ActualWidth, root.ActualHeight));
            }
            bitmap.Render(backdrop);
            bitmap.Render(root);

            PngBitmapEncoder encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));

            string folder = Path.GetDirectoryName(path);
            if (!string.IsNullOrEmpty(folder)) Directory.CreateDirectory(folder);
            using (FileStream stream = File.Create(path))
            {
                encoder.Save(stream);
            }
        }

        // ---- 小件 ----------------------------------------------------------------------

        private static TextBlock Heading(string text)
        {
            return new TextBlock
            {
                Text = text,
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 22,
                FontWeight = FontWeights.SemiBold
            };
        }

        private static TextBlock Subtitle(string text)
        {
            return new TextBlock
            {
                Text = text,
                Foreground = Theme.TextSecondaryBrush,
                FontSize = 13,
                TextWrapping = TextWrapping.Wrap,
                Margin = new Thickness(0, 7, 0, 0)
            };
        }

        /// <summary>
        /// 没有滚动条的日志框。TextBox 会画出系统滚动条（浅灰、直角，和这个窗口完全不是一套
        /// 语言）；ScrollViewer 把条藏起来仍然能滚轮翻，什么都不损失。
        /// </summary>
        private sealed class LogView
        {
            private const int MaxLines = 500;

            private readonly Queue<string> _lines = new Queue<string>();
            private readonly TextBlock _text;
            private readonly ScrollViewer _scroller;

            public LogView(double minHeight)
            {
                _text = new TextBlock
                {
                    FontFamily = Theme.MonoFont,
                    FontSize = 11,
                    Foreground = new SolidColorBrush(Color.FromRgb(0xB8, 0xB8, 0xB8)),
                    TextWrapping = TextWrapping.Wrap
                };

                _scroller = new ScrollViewer
                {
                    VerticalScrollBarVisibility = ScrollBarVisibility.Hidden,
                    HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
                    Focusable = false,
                    Content = _text
                };

                Host = new Border
                {
                    Background = new SolidColorBrush(Color.FromRgb(0x11, 0x11, 0x11)),
                    BorderBrush = new SolidColorBrush(Color.FromRgb(0x2E, 0x2E, 0x2E)),
                    BorderThickness = new Thickness(1),
                    CornerRadius = new CornerRadius(Theme.ControlRadius),
                    Padding = new Thickness(10, 8, 10, 8),
                    MinHeight = minHeight,
                    Child = _scroller
                };
            }

            public Border Host { get; private set; }

            /// <summary>不带软换行提示的原文，复制到剪贴板的是这一份。</summary>
            public string RawText
            {
                get { lock (_lines) { return string.Join(Environment.NewLine, _lines); } }
            }

            public void Append(string line)
            {
                lock (_lines)
                {
                    _lines.Enqueue(line ?? string.Empty);
                    while (_lines.Count > MaxLines) _lines.Dequeue();
                }
                Flush();
            }

            public void Reset(string text)
            {
                lock (_lines)
                {
                    _lines.Clear();
                    if (!string.IsNullOrEmpty(text))
                    {
                        foreach (string line in text.Replace("\r\n", "\n").Split('\n')) _lines.Enqueue(line);
                    }
                }
                Flush();
            }

            private void Flush()
            {
                System.Text.StringBuilder display = new System.Text.StringBuilder();
                lock (_lines)
                {
                    foreach (string line in _lines)
                    {
                        if (display.Length > 0) display.AppendLine();
                        SoftWrap(line, display);
                    }
                }
                _text.Text = display.ToString();
                _scroller.ScrollToEnd();
            }

            /// <summary>
            /// 插零宽空格让长路径能断行。WPF 只在空白与 CJK 之间换行，机器生成的路径
            /// （C:\Users\…\Mooring\Mooring.exe）会一路冲出右边缘，把真正的原因挤出视野。
            /// 这些提示字符不进剪贴板——RawText 保留原文。
            /// </summary>
            private static void SoftWrap(string line, System.Text.StringBuilder target)
            {
                const char Hint = '\u200B';
                const int MaxRun = 18;

                int run = 0;
                for (int i = 0; i < line.Length; i++)
                {
                    char c = line[i];
                    target.Append(c);

                    if (c == '\\' || c == '/' || c == ':' || c == '_' || c == '-')
                    {
                        target.Append(Hint);
                        run = 0;
                        continue;
                    }
                    if (c == ' ' || c == '\t')
                    {
                        run = 0;
                        continue;
                    }

                    run++;
                    if (run >= MaxRun)
                    {
                        target.Append(Hint);
                        run = 0;
                    }
                }
            }
        }

        private static void AppendLog(LogView box, string line)
        {
            if (box == null) return;
            box.Append(line);
        }

        protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
        {
            // 装到一半关窗会留下拷了一半的目录：等后台线程回来、结果页起来再允许关。
            if (_running)
            {
                e.Cancel = true;
                return;
            }
            base.OnClosing(e);
        }
    }
}
