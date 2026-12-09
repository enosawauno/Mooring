// 收尾两页：一页是绿勾说做完了，一页是红叉加日志说没做成。形状相同，含义相反。

using System;
using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace Mooring.Setup
{
    internal sealed partial class SetupWindow
    {
        private void ShowResult(string installDir)
        {
            ShowPage(BuildResultPage(installDir));
        }

        private void ShowFailure(string error, bool showLog = true)
        {
            ShowPage(BuildFailurePage(error, showLog));
        }

        private UIElement BuildFailurePage(string error, bool showLog = true)
        {
            StackPanel head = new StackPanel
            {
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Top
            };

            head.Children.Add(FailureMark());

            head.Children.Add(new TextBlock
            {
                Text = _uninstall ? "卸载失败" : "安装失败",
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 22,
                FontWeight = FontWeights.SemiBold,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 10, 0, 0)
            });

            head.Children.Add(new TextBlock
            {
                Text = string.IsNullOrEmpty(error)
                    ? (_uninstall ? "卸载没有完成，原因未知" : "安装没有完成，原因未知")
                    : error,
                Foreground = Theme.TextSecondaryBrush,
                FontSize = 13,
                LineHeight = 20,
                TextWrapping = TextWrapping.Wrap,
                TextAlignment = TextAlignment.Center,
                MaxWidth = 460,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 6, 0, 0)
            });

            StackPanel buttons = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                HorizontalAlignment = HorizontalAlignment.Right,
                Margin = new Thickness(0, 12, 0, 0)
            };

            // 复制链接放在按钮行最左：它属于"现在能做什么"，不该从上方日志里抢高度。
            if (showLog)
            {
                string headline = string.IsNullOrEmpty(error)
                    ? (_uninstall ? "卸载没有完成" : "安装没有完成")
                    : error;
                FlatButton copy = CopyButton(_resultLog, "复制错误信息",
                    () => "Mooring " + _version + (_uninstall ? " 卸载失败" : " 安装失败") +
                          Environment.NewLine + headline);
                copy.VerticalAlignment = VerticalAlignment.Center;
                copy.Margin = new Thickness(0, 0, 12, 0);
                buttons.Children.Add(copy);
            }

            FlatButton close = new FlatButton("关闭");
            close.MinWidth = 96;
            close.Margin = new Thickness(0, 0, 8, 0);
            System.Windows.Automation.AutomationProperties.SetAutomationId(close, "SetupFailureClose");
            close.Click += (sender, e) => { ExitCode = 1; Close(); };
            buttons.Children.Add(close);

            FlatButton retry = new FlatButton(_uninstall ? "重新卸载" : "重新安装", true);
            retry.MinWidth = 96;
            System.Windows.Automation.AutomationProperties.SetAutomationId(retry, "SetupRetry");
            retry.Click += (sender, e) => { ExitCode = 0; ShowPage(BuildWelcome()); };
            buttons.Children.Add(retry);

            // 三行：标题、日志（吃掉剩余高度）、按钮。用 StackPanel 时日志会长过按钮行。
            Grid grid = new Grid();
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            // 失败时光晕转红：同一种处理，相反的含义。
            TintGlow(Theme.AccentRed);

            grid.Children.Add(head);

            if (showLog)
            {
                _resultLog = new LogView(80);
                _resultLog.Reset(_core.LogText);
                _resultLog.Host.Margin = new Thickness(0, 16, 0, 0);
                _resultLog.Host.MaxWidth = 460;
                _resultLog.Host.HorizontalAlignment = HorizontalAlignment.Center;
                _resultLog.Host.VerticalAlignment = VerticalAlignment.Stretch;
                Grid.SetRow(_resultLog.Host, 1);
                grid.Children.Add(_resultLog.Host);
            }

            Grid.SetRow(buttons, 2);
            grid.Children.Add(buttons);
            return grid;
        }

        /// <summary>红圆盘 + 白色圆头叉，绿勾的对立面。</summary>
        private static UIElement FailureMark()
        {
            Canvas canvas = new Canvas
            {
                Width = 58,
                Height = 58,
                HorizontalAlignment = HorizontalAlignment.Center
            };

            canvas.Children.Add(new System.Windows.Shapes.Ellipse
            {
                Width = 58,
                Height = 58,
                Fill = Theme.AccentRedBrush
            });

            canvas.Children.Add(new System.Windows.Shapes.Path
            {
                Data = Geometry.Parse("M 20,20 L 38,38 M 38,20 L 20,38"),
                Stroke = Brushes.White,
                StrokeThickness = 4.6,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round
            });
            return canvas;
        }

        private UIElement BuildResultPage(string installDir)
        {
            StackPanel content = new StackPanel
            {
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Top,
                Margin = new Thickness(0, 10, 0, 0)
            };

            content.Children.Add(SuccessMark());

            content.Children.Add(new TextBlock
            {
                Text = _uninstall ? "卸载完成" : "安装完成",
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 22,
                FontWeight = FontWeights.SemiBold,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 18, 0, 0)
            });

            content.Children.Add(new TextBlock
            {
                Text = _uninstall ? "Mooring 已从这台电脑移除" : "已安装到 " + installDir,
                Foreground = Theme.TextSecondaryBrush,
                FontSize = 13,
                TextWrapping = TextWrapping.Wrap,
                TextAlignment = TextAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 10, 0, 0)
            });

            string hint;
            if (_uninstall)
            {
                hint = _keepSettings != null && _keepSettings.IsChecked == true
                    ? "设置与意图记录按选择保留在 " + InstallerCore.SettingsDir
                    : "设置与意图记录已一并删除";
            }
            else
            {
                hint = "入口在通知区域：任务栏右侧，可能折叠在 ^ 里\r\n" +
                       "左键弹面板，右键出菜单；关掉窗口不退出，巡检仍在后台跑";
            }

            content.Children.Add(new TextBlock
            {
                Text = hint,
                Foreground = Theme.TextTertiaryBrush,
                FontSize = 11.5,
                LineHeight = 19,
                TextWrapping = TextWrapping.Wrap,
                TextAlignment = TextAlignment.Center,
                MaxWidth = 512,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 10, 0, 0)
            });

            StackPanel buttons = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                HorizontalAlignment = HorizontalAlignment.Right
            };

            FlatButton done = new FlatButton("完成", _uninstall);
            done.MinWidth = 96;
            done.Margin = new Thickness(0, 0, 8, 0);
            done.Click += (sender, e) => Close();
            buttons.Children.Add(done);

            if (!_uninstall)
            {
                FlatButton open = new FlatButton("打开 Mooring", true);
                open.MinWidth = 96;
                // 先启动再让开：活干完之后这个窗口没有别的话要说，压在刚打开的应用上面
                // 只会让人以为还在装。
                open.Click += (sender, e) =>
                {
                    OpenApp(installDir);
                    Close();
                };
                buttons.Children.Add(open);
            }

            Grid grid = new Grid();
            grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            grid.Children.Add(content);
            Grid.SetRow(buttons, 1);
            grid.Children.Add(buttons);
            return grid;
        }

        /// <summary>绿圆盘 + 白色圆头勾：这一页唯一的焦点。</summary>
        private static UIElement SuccessMark()
        {
            Canvas canvas = new Canvas
            {
                Width = 58,
                Height = 58,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 6, 0, 0)
            };

            canvas.Children.Add(new System.Windows.Shapes.Ellipse
            {
                Width = 58,
                Height = 58,
                Fill = Theme.AccentGreenBrush
            });

            canvas.Children.Add(new System.Windows.Shapes.Path
            {
                Data = Geometry.Parse("M 16,30 L 25,39 L 42,20"),
                Stroke = Brushes.White,
                StrokeThickness = 4.6,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                StrokeLineJoin = PenLineJoin.Round
            });
            return canvas;
        }

        private static void OpenApp(string installDir)
        {
            try
            {
                string exe = Path.Combine(installDir, "Mooring.exe");
                if (File.Exists(exe)) Process.Start(exe);
            }
            catch (Exception)
            {
                // 窗口马上就要关，文件确实在盘上，这里没有可补救的。
            }
        }
    }
}
