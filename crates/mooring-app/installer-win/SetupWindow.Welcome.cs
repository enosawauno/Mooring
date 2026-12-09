// 开工前唯一一页：选项、目录、两个按钮。不在这一页之外再问第二遍。

using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace Mooring.Setup
{
    internal sealed partial class SetupWindow
    {
        private UIElement BuildWelcome()
        {
            StackPanel stack = new StackPanel();

            stack.Children.Add(Heading(_uninstall ? "卸载 Mooring " + _version : "安装 Mooring " + _version));
            if (_uninstall)
            {
                stack.Children.Add(Subtitle("将从这台电脑移除 Mooring 的程序文件、快捷方式和开机启动项"));
            }

            stack.Children.Add(_uninstall ? Group(BuildUninstallOptions()) : Group(BuildInstallOptions()));

            StackPanel buttons = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                HorizontalAlignment = HorizontalAlignment.Right
            };

            FlatButton cancel = new FlatButton("取消");
            cancel.Margin = new Thickness(0, 0, 8, 0);
            cancel.Click += (sender, e) => CancelWork();
            buttons.Children.Add(cancel);

            FlatButton primary = new FlatButton(_uninstall ? "卸载" : "安装", true);
            primary.MinWidth = 96;
            primary.Click += (sender, e) => StartWork();
            buttons.Children.Add(primary);

            return PageLayout(stack, buttons);
        }

        private UIElement BuildInstallOptions()
        {
            StackPanel stack = new StackPanel();

            // 不写"安装位置"标签：这一页只有一个输入框，让它和下面的勾选框起止对齐，
            // 省下的 78 px 留给路径本身。
            Grid row = new Grid();

            _installDirBox = new DarkTextBox
            {
                Text = InstallerCore.DefaultInstallDir,
                IsReadOnly = true,
                Focusable = false,
                // 右侧留出内联按钮占的那一条，长路径不会钻到按钮底下。
                Padding = new Thickness(10, 2, 74, 2)
            };
            row.Children.Add(_installDirBox);

            FlatButton browse = new FlatButton("更改…");
            browse.Height = 22;
            browse.Padding = new Thickness(8, 0, 8, 0);
            browse.FontSize = 12;
            browse.Background = Brushes.Transparent;
            browse.Foreground = Theme.AccentGreenBrush;
            browse.Focusable = false;
            browse.Cursor = Cursors.Hand;
            browse.HorizontalAlignment = HorizontalAlignment.Right;
            browse.VerticalAlignment = VerticalAlignment.Center;
            browse.Margin = new Thickness(0, 0, 6, 0);
            browse.Click += (sender, e) => BrowseInstallDir();
            row.Children.Add(browse);

            stack.Children.Add(row);

            _startApp = new DarkCheckBox
            {
                Content = "安装完成后立即启动 Mooring",
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 13,
                IsChecked = true,
                Margin = new Thickness(0, 18, 0, 0)
            };
            stack.Children.Add(_startApp);

            _desktopShortcut = new DarkCheckBox
            {
                Content = "在桌面创建快捷方式",
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 13,
                IsChecked = true,
                Margin = new Thickness(0, 12, 0, 0)
            };
            stack.Children.Add(_desktopShortcut);

            return stack;
        }

        private UIElement BuildUninstallOptions()
        {
            StackPanel stack = new StackPanel();

            // 与安装页同一个形状：路径占满整行，两页卡片因此落在同一条边上。
            TextBox path = new DarkTextBox
            {
                Text = InstallerCore.InstalledDir,
                IsReadOnly = true,
                Focusable = false
            };
            stack.Children.Add(path);

            _keepSettings = new DarkCheckBox
            {
                Content = "保留我的设置",
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 13,
                IsChecked = true,
                Margin = new Thickness(0, 18, 0, 0)
            };
            stack.Children.Add(_keepSettings);

            return stack;
        }

        private void BrowseInstallDir()
        {
            using (System.Windows.Forms.FolderBrowserDialog dialog = new System.Windows.Forms.FolderBrowserDialog())
            {
                dialog.Description = "选择 Mooring 的安装位置";
                dialog.SelectedPath = _installDirBox.Text;
                dialog.ShowNewFolderButton = true;

                if (dialog.ShowDialog() == System.Windows.Forms.DialogResult.OK)
                {
                    _installDirBox.Text = System.IO.Path.Combine(dialog.SelectedPath, "Mooring");
                }
            }
        }
    }
}
