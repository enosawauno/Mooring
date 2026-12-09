// 取消之后那一页。
//
// 取消是一个真实结局，不是再问一遍：这一页说明什么都没改，然后自己关掉，
// 用户不用点第二次，也不会卡在一个反复追问的对话框上。

using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;

namespace Mooring.Setup
{
    internal sealed partial class SetupWindow
    {
        private void CancelWork()
        {
            if (_running) return;

            ExitCode = 0;
            ShowPage(BuildCancelledPage());

            DispatcherTimer timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(1800) };
            timer.Tick += (sender, e) =>
            {
                timer.Stop();
                CloseOnce();
            };
            timer.Start();
        }

        /// <summary>自关与"关闭"按钮都会走到这里，关两次 WPF 会抛异常。</summary>
        private void CloseOnce()
        {
            if (_closed) return;
            _closed = true;
            Close();
        }

        /// <summary>中性的结局：没有绿勾、没有红叉，什么都没改。</summary>
        private UIElement BuildCancelledPage()
        {
            StackPanel content = new StackPanel
            {
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Top,
                Margin = new Thickness(0, 26, 0, 0)
            };

            content.Children.Add(new TextBlock
            {
                Text = _uninstall ? "已取消卸载" : "已取消安装",
                Foreground = Theme.TextPrimaryBrush,
                FontSize = 22,
                FontWeight = FontWeights.SemiBold,
                HorizontalAlignment = HorizontalAlignment.Center
            });

            content.Children.Add(new TextBlock
            {
                Text = _uninstall ? "您已取消卸载，没有对系统做任何更改" : "您已取消安装，没有对系统做任何更改",
                Foreground = Theme.TextSecondaryBrush,
                FontSize = 13,
                TextWrapping = TextWrapping.Wrap,
                TextAlignment = TextAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 10, 0, 0)
            });

            StackPanel buttons = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                HorizontalAlignment = HorizontalAlignment.Right
            };

            FlatButton close = new FlatButton("关闭", true);
            close.MinWidth = 96;
            System.Windows.Automation.AutomationProperties.SetAutomationId(close, "SetupCancelledClose");
            close.Click += (sender, e) => CloseOnce();
            buttons.Children.Add(close);

            return PageLayout(content, buttons);
        }
    }
}
