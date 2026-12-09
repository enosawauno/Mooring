// 窗口外壳：圆角深色面板、自绘标题栏、关闭按钮，以及每页共用的骨架。
//
// 窗口本身透明、四周留 18 px，投影才有地方落；面板 1 px 描边 + 14 圆角 + 中上方一团
// 很淡的品牌绿光晕。这些数字与 QuadVitals 的安装器逐项一致，改一处两边就对不上。

using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;

namespace Mooring.Setup
{
    internal sealed partial class SetupWindow
    {
        private UIElement BuildShell()
        {
            Grid rows = new Grid();
            rows.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            rows.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });

            rows.Children.Add(BuildTitleBar());

            _host = new Grid { Margin = new Thickness(26, 4, 26, 22) };
            Grid.SetRow(_host, 1);
            rows.Children.Add(_host);

            // 光晕挂在外壳上而不是页里：页自己有边界，裁在外壳描边处会露出一圈硬边。
            _glow = SoftGlow(Theme.AccentGreen);

            Grid shellContent = new Grid();
            shellContent.Children.Add(_glow);
            shellContent.Children.Add(rows);

            Border shell = new Border
            {
                Background = Theme.BgBaseBrush,
                BorderBrush = new SolidColorBrush(Color.FromRgb(0x2C, 0x2C, 0x2C)),
                BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(14),
                Effect = new DropShadowEffect
                {
                    Color = Colors.Black,
                    BlurRadius = 24,
                    ShadowDepth = 0,
                    Opacity = 0.55
                },
                Child = shellContent
            };

            Grid outer = new Grid { Margin = new Thickness(18) };
            outer.Children.Add(shell);
            return outer;
        }

        private UIElement BuildTitleBar()
        {
            Grid bar = new Grid { Height = 46, Background = Brushes.Transparent };
            bar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            bar.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            bar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            StackPanel left = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(22, 0, 0, 0)
            };
            left.Children.Add(AppIcon());
            left.Children.Add(new TextBlock
            {
                Text = _uninstall ? "Mooring 卸载" : "Mooring 安装",
                Foreground = Theme.TextSecondaryBrush,
                FontSize = 12.5,
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(9, 1, 0, 0)
            });

            bar.Children.Add(left);

            _closeButton = CaptionClose();
            _closeButton.Click += (sender, e) => Close();
            Grid.SetColumn(_closeButton, 2);
            bar.Children.Add(_closeButton);

            bar.MouseLeftButtonDown += (sender, e) =>
            {
                if (e.ButtonState == MouseButtonState.Pressed && !_running) DragMove();
            };
            return bar;
        }

        /// <summary>
        /// 关闭按钮画成两道圆头斜线，不用系统模板：Aero2 的按钮模板在悬停时铺一块浅色矩形，
        /// 在深色外壳上就是一块脏色斑。
        /// </summary>
        private static Button CaptionClose()
        {
            Button button = new Button
            {
                Width = 42,
                Height = 36,
                Margin = new Thickness(0, 0, 2, 0),
                Foreground = Theme.TextSecondaryBrush,
                Background = Brushes.Transparent,
                BorderThickness = new Thickness(0),
                Cursor = Cursors.Hand,
                Focusable = false,
                HorizontalAlignment = HorizontalAlignment.Right,
                VerticalAlignment = VerticalAlignment.Center,
                Template = BuildCaptionTemplate()
            };

            System.Windows.Automation.AutomationProperties.SetAutomationId(button, "SetupClose");
            System.Windows.Automation.AutomationProperties.SetName(button, "关闭");

            Canvas glyph = new Canvas { Width = 21, Height = 21 };
            glyph.Children.Add(CaptionLine(button, 4, 4, 17, 17));
            glyph.Children.Add(CaptionLine(button, 17, 4, 4, 17));
            button.Content = glyph;

            button.MouseEnter += (sender, e) => button.Foreground = Theme.TextPrimaryBrush;
            button.MouseLeave += (sender, e) => button.Foreground = Theme.TextSecondaryBrush;
            return button;
        }

        private static System.Windows.Shapes.Line CaptionLine(Button owner,
                                                              double x1, double y1,
                                                              double x2, double y2)
        {
            System.Windows.Shapes.Line line = new System.Windows.Shapes.Line
            {
                X1 = x1,
                Y1 = y1,
                X2 = x2,
                Y2 = y2,
                StrokeThickness = 3.5,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round
            };
            line.SetBinding(System.Windows.Shapes.Shape.StrokeProperty,
                new System.Windows.Data.Binding("Foreground") { Source = owner });
            return line;
        }

        private static ControlTemplate BuildCaptionTemplate()
        {
            ControlTemplate template = new ControlTemplate(typeof(Button));

            FrameworkElementFactory border = new FrameworkElementFactory(typeof(Border));
            border.SetValue(Border.BackgroundProperty, Brushes.Transparent);
            border.SetValue(Border.BorderThicknessProperty, new Thickness(0));

            FrameworkElementFactory presenter = new FrameworkElementFactory(typeof(ContentPresenter));
            presenter.SetValue(HorizontalAlignmentProperty, HorizontalAlignment.Center);
            presenter.SetValue(VerticalAlignmentProperty, VerticalAlignment.Center);
            border.AppendChild(presenter);

            template.VisualTree = border;
            return template;
        }

        private UIElement AppIcon()
        {
            try
            {
                using (System.Drawing.Icon icon = System.Drawing.Icon.ExtractAssociatedIcon(InstallerCore.SelfPath()))
                {
                    if (icon != null)
                    {
                        return new Image
                        {
                            Source = Imaging.CreateBitmapSourceFromHIcon(icon.Handle, Int32Rect.Empty,
                                                                        BitmapSizeOptions.FromEmptyOptions()),
                            Width = 16,
                            Height = 16,
                            VerticalAlignment = VerticalAlignment.Center
                        };
                    }
                }
            }
            catch (Exception)
            {
                // 取不到图标就只留标题文字。
            }
            return new Border { Width = 16, Height = 16 };
        }

        /// <summary>内容贴顶、按钮贴底：只有几行内容的那一页才不会看起来半空。</summary>
        private static UIElement PageLayout(UIElement content, UIElement buttons)
        {
            Grid grid = new Grid();
            grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            content.SetValue(VerticalAlignmentProperty, VerticalAlignment.Top);
            grid.Children.Add(content);

            Grid.SetRow(buttons, 1);
            grid.Children.Add(buttons);
            return grid;
        }

        /// <summary>顺利时绿、失败时红；光晕是整窗的，换色而不是换控件。</summary>
        private void TintGlow(Color tint)
        {
            if (_glow == null) return;
            _glow.Fill = SoftGlow(tint).Fill;
        }

        /// <summary>把可操作的行收进一张卡片：标题块与控件因此读成两层，而不是一列平铺。</summary>
        private static Border Group(UIElement content)
        {
            return new Border
            {
                Background = Theme.SurfaceCardBrush,
                CornerRadius = new CornerRadius(14),
                Padding = new Thickness(18, 16, 18, 16),
                Margin = new Thickness(0, 22, 0, 0),
                Child = content
            };
        }

        /// <summary>安装进行中把标题栏的 X 变灰：能点却什么都不发生，读起来像卡死。</summary>
        private void SetBusy(bool busy)
        {
            if (_closeButton == null) return;
            _closeButton.IsEnabled = !busy;
            _closeButton.Opacity = busy ? 0.3 : 1.0;
        }

        /// <summary>
        /// 页面背后极淡的径向光：中间偏一点品牌色，到边缘完全透明。窗口其余部分是一整块
        /// #1A1A1A，只剩一个图标会显得平；透明度压在 12% 以下，不跟文字抢。
        /// </summary>
        private static System.Windows.Shapes.Rectangle SoftGlow(Color tint)
        {
            RadialGradientBrush brush = new RadialGradientBrush
            {
                Center = new Point(0.5, 0.38),
                GradientOrigin = new Point(0.5, 0.38),
                RadiusX = 1.0,
                RadiusY = 1.0
            };
            brush.GradientStops.Add(new GradientStop(Color.FromArgb(0x1C, tint.R, tint.G, tint.B), 0.0));
            brush.GradientStops.Add(new GradientStop(Color.FromArgb(0x0E, tint.R, tint.G, tint.B), 0.35));
            brush.GradientStops.Add(new GradientStop(Color.FromArgb(0x04, tint.R, tint.G, tint.B), 0.70));
            brush.GradientStops.Add(new GradientStop(Color.FromArgb(0x00, tint.R, tint.G, tint.B), 1.0));
            brush.Freeze();

            return new System.Windows.Shapes.Rectangle
            {
                Fill = brush,
                IsHitTestVisible = false
            };
        }
    }
}
