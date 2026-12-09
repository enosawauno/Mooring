// 安装器的设计系统：令牌 + 三种控件。
//
// 与 QuadVitals 的安装器同一套值（#1A1A1A 底、卡片 #303030、控件圆角 10、品牌绿 #1DB954、
// 铺在绿上的字用近黑）。这里只留安装器真正用到的那几个控件，整份搬过来会带进一堆
// 用不上的图表与列表样式。

using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace Mooring.Setup
{
    /// <summary>设计令牌。WPF 的 XAML 编译器在打包机上没有，全部用 C# 构造。</summary>
    public static class Theme
    {
        public static readonly Color BgBase = Color.FromRgb(0x1A, 0x1A, 0x1A);
        public static readonly Color SurfaceCard = Color.FromRgb(0x30, 0x30, 0x30);
        public static readonly Color SurfaceHover = Color.FromRgb(0x3A, 0x3A, 0x3A);
        public static readonly Color BorderSubtle = Color.FromRgb(0x44, 0x44, 0x44);
        public static readonly Color BorderStrong = Color.FromRgb(0x4A, 0x4A, 0x4A);

        public static readonly Color TextPrimary = Color.FromRgb(0xFF, 0xFF, 0xFF);
        // 说明文字用 #B0B0B0：深色底上 #6E6E6E 只有 2.6:1，读不清。
        public static readonly Color TextSecondary = Color.FromRgb(0xB0, 0xB0, 0xB0);
        public static readonly Color TextTertiary = Color.FromRgb(0x9A, 0x9A, 0x9A);
        public static readonly Color TextFaint = Color.FromRgb(0x6E, 0x6E, 0x6E);

        public static readonly Color AccentGreen = Color.FromRgb(0x1D, 0xB9, 0x54);
        // 16 px 小方块上铺满饱和绿会发光，勾选框用哑一档的绿。
        public static readonly Color AccentGreenFill = Color.FromRgb(0x1E, 0x9E, 0x53);
        public static readonly Color AccentGreenEdge = Color.FromRgb(0x17, 0x80, 0x3F);
        public static readonly Color AccentRed = Color.FromRgb(0xD2, 0x47, 0x47);
        public static readonly Color ButtonGrey = Color.FromRgb(0x47, 0x47, 0x47);
        // 白字在 #1DB954 上只有 2.4:1，绿底上的字一律近黑。
        public static readonly Color OnAccent = Color.FromRgb(0x0B, 0x0B, 0x0B);

        public static readonly Brush BgBaseBrush = Freeze(new SolidColorBrush(BgBase));
        public static readonly Brush SurfaceCardBrush = Freeze(new SolidColorBrush(SurfaceCard));
        public static readonly Brush SurfaceHoverBrush = Freeze(new SolidColorBrush(SurfaceHover));
        public static readonly Brush BorderSubtleBrush = Freeze(new SolidColorBrush(BorderSubtle));
        public static readonly Brush BorderStrongBrush = Freeze(new SolidColorBrush(BorderStrong));
        public static readonly Brush TextPrimaryBrush = Freeze(new SolidColorBrush(TextPrimary));
        public static readonly Brush TextSecondaryBrush = Freeze(new SolidColorBrush(TextSecondary));
        public static readonly Brush TextTertiaryBrush = Freeze(new SolidColorBrush(TextTertiary));
        public static readonly Brush TextFaintBrush = Freeze(new SolidColorBrush(TextFaint));
        public static readonly Brush AccentGreenBrush = Freeze(new SolidColorBrush(AccentGreen));
        public static readonly Brush AccentGreenFillBrush = Freeze(new SolidColorBrush(AccentGreenFill));
        public static readonly Brush AccentGreenEdgeBrush = Freeze(new SolidColorBrush(AccentGreenEdge));
        public static readonly Brush AccentRedBrush = Freeze(new SolidColorBrush(AccentRed));
        public static readonly Brush OnAccentBrush = Freeze(new SolidColorBrush(OnAccent));
        public static readonly Brush ButtonGreyBrush = Freeze(new SolidColorBrush(ButtonGrey));

        public const double ControlRadius = 10;

        public static readonly FontFamily UiFont =
            new FontFamily("Segoe UI, Microsoft YaHei UI, Microsoft YaHei");

        public static readonly FontFamily MonoFont =
            new FontFamily("Consolas, Cascadia Mono, Courier New");

        private static Brush Freeze(Brush brush)
        {
            brush.Freeze();
            return brush;
        }
    }

    /// <summary>悬停放大、按下缩小、松手回弹一点点。整页唯一"活着"的动效。</summary>
    public static class Spring
    {
        public static void Attach(FrameworkElement element)
        {
            if (element == null) return;

            ScaleTransform scale = new ScaleTransform(1, 1);
            element.RenderTransformOrigin = new Point(0.5, 0.5);
            element.RenderTransform = scale;

            bool pressed = false;

            element.MouseEnter += (sender, e) => Animate(scale, pressed ? 0.96 : 1.05, 110, false);
            element.MouseLeave += (sender, e) => Animate(scale, 1.0, 110, false);
            element.PreviewMouseLeftButtonDown += (sender, e) => { pressed = true; Animate(scale, 0.96, 90, false); };
            element.PreviewMouseLeftButtonUp += (sender, e) =>
            {
                if (!pressed) return;
                pressed = false;
                Animate(scale, element.IsMouseOver ? 1.05 : 1.0, 150, true);
            };
            // 按下后右键或失去捕获也要回弹，否则按钮停在缩小的状态上。
            element.LostMouseCapture += (sender, e) =>
            {
                if (!pressed) return;
                pressed = false;
                Animate(scale, element.IsMouseOver ? 1.05 : 1.0, 150, true);
            };
            element.IsEnabledChanged += (sender, e) =>
            {
                if (element.IsEnabled) return;
                pressed = false;
                Animate(scale, 1.0, 90, false);
            };
        }

        private static void Animate(ScaleTransform scale, double to, int ms, bool settle)
        {
            DoubleAnimation animation = new DoubleAnimation
            {
                To = to,
                Duration = TimeSpan.FromMilliseconds(ms),
                FillBehavior = FillBehavior.HoldEnd
            };
            if (settle)
            {
                animation.EasingFunction = new BackEase { Amplitude = 0.3, EasingMode = EasingMode.EaseOut };
            }
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, animation);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, animation);
        }
    }

    /// <summary>主按钮（品牌绿铺近黑字）与次按钮（中性灰）。圆角、无边框、悬停微放大。</summary>
    public class FlatButton : Button
    {
        public FlatButton(string text, bool primary = false, bool spring = true)
        {
            Content = text;
            FontSize = 12.5;
            Padding = new Thickness(14, 7, 14, 7);
            Cursor = Cursors.Hand;
            SnapsToDevicePixels = true;

            Background = primary ? Theme.AccentGreenBrush : Theme.ButtonGreyBrush;
            BorderThickness = new Thickness(0);
            Foreground = primary ? Theme.OnAccentBrush : Theme.TextPrimaryBrush;

            // 默认焦点框是白底上那种黑色虚点框，在深色面上像一道脏线；改成描边变绿。
            FocusVisualStyle = null;
            Template = BuildTemplate();

            if (spring)
            {
                Spring.Attach(this);
            }
            else
            {
                SolidColorBrush idle = Background as SolidColorBrush;
                if (idle != null)
                {
                    SolidColorBrush hover = new SolidColorBrush(Lift(idle.Color));
                    hover.Freeze();
                    MouseEnter += (sender, e) => Background = hover;
                    MouseLeave += (sender, e) => Background = idle;
                }
            }
        }

        private static Color Lift(Color color)
        {
            return Color.FromRgb(
                (byte)(color.R + (255 - color.R) * 0.14),
                (byte)(color.G + (255 - color.G) * 0.14),
                (byte)(color.B + (255 - color.B) * 0.14));
        }

        private static ControlTemplate BuildTemplate()
        {
            ControlTemplate template = new ControlTemplate(typeof(Button));

            FrameworkElementFactory border = new FrameworkElementFactory(typeof(Border));
            border.Name = "border";
            border.SetValue(Border.CornerRadiusProperty, new CornerRadius(Theme.ControlRadius));
            border.SetValue(Border.BackgroundProperty, new TemplateBindingExtension(BackgroundProperty));
            border.SetValue(Border.BorderBrushProperty, new TemplateBindingExtension(BorderBrushProperty));
            border.SetValue(Border.BorderThicknessProperty, new TemplateBindingExtension(BorderThicknessProperty));
            border.SetValue(Border.PaddingProperty, new TemplateBindingExtension(PaddingProperty));

            FrameworkElementFactory presenter = new FrameworkElementFactory(typeof(ContentPresenter));
            presenter.SetValue(HorizontalAlignmentProperty, HorizontalAlignment.Center);
            presenter.SetValue(VerticalAlignmentProperty, VerticalAlignment.Center);
            border.AppendChild(presenter);
            template.VisualTree = border;

            Trigger focus = new Trigger { Property = IsKeyboardFocusedProperty, Value = true };
            Setter focusEdge = new Setter(Border.BorderBrushProperty, Theme.AccentGreenBrush);
            focusEdge.TargetName = "border";
            focus.Setters.Add(focusEdge);
            template.Triggers.Add(focus);

            return template;
        }
    }

    /// <summary>深色输入框。直角系统和旁边圆角的按钮并排放会显得不齐，模板必须自建。</summary>
    public class DarkTextBox : TextBox
    {
        public DarkTextBox()
        {
            Background = Theme.SurfaceHoverBrush;
            Foreground = Theme.TextPrimaryBrush;
            BorderBrush = Theme.BorderSubtleBrush;
            BorderThickness = new Thickness(1);
            CaretBrush = Theme.TextPrimaryBrush;
            FontSize = 12.5;
            // 垂直内边距 2：30 px 的框扣掉边框只剩 24，中文行高要留够，否则上下被圆角裁掉。
            Padding = new Thickness(8, 2, 8, 2);
            VerticalContentAlignment = VerticalAlignment.Center;
            Height = 30;
            FocusVisualStyle = null;
            Template = BuildTemplate();
        }

        private static ControlTemplate BuildTemplate()
        {
            ControlTemplate template = new ControlTemplate(typeof(TextBox));

            FrameworkElementFactory border = new FrameworkElementFactory(typeof(Border));
            border.Name = "border";
            border.SetValue(Border.CornerRadiusProperty, new CornerRadius(Theme.ControlRadius));
            border.SetValue(Border.BackgroundProperty, new TemplateBindingExtension(BackgroundProperty));
            border.SetValue(Border.BorderBrushProperty, new TemplateBindingExtension(BorderBrushProperty));
            border.SetValue(Border.BorderThicknessProperty, new TemplateBindingExtension(BorderThicknessProperty));
            border.SetValue(SnapsToDevicePixelsProperty, true);
            // 内边距交给外层 Border；放到内容宿主上会把文字挤到只剩上半截。
            border.SetValue(Border.PaddingProperty, new TemplateBindingExtension(PaddingProperty));

            FrameworkElementFactory host = new FrameworkElementFactory(typeof(ScrollViewer));
            host.Name = "PART_ContentHost";
            host.SetValue(ScrollViewer.HorizontalScrollBarVisibilityProperty, ScrollBarVisibility.Hidden);
            host.SetValue(ScrollViewer.VerticalScrollBarVisibilityProperty, ScrollBarVisibility.Hidden);
            host.SetValue(VerticalAlignmentProperty, VerticalAlignment.Stretch);

            border.AppendChild(host);
            template.VisualTree = border;

            Trigger mouse = new Trigger { Property = IsMouseOverProperty, Value = true };
            Setter mouseEdge = new Setter(Border.BorderBrushProperty, Theme.BorderStrongBrush);
            mouseEdge.TargetName = "border";
            mouse.Setters.Add(mouseEdge);
            template.Triggers.Add(mouse);

            return template;
        }
    }

    /// <summary>勾选框：18 px 圆角方块，选中铺哑光绿加深绿边，对勾是白色圆头笔画。</summary>
    public class DarkCheckBox : CheckBox
    {
        public DarkCheckBox()
        {
            Foreground = Theme.TextPrimaryBrush;
            FontSize = 12.5;
            VerticalContentAlignment = VerticalAlignment.Center;
            FocusVisualStyle = null;

            ControlTemplate template = new ControlTemplate(typeof(CheckBox));
            FrameworkElementFactory root = new FrameworkElementFactory(typeof(StackPanel));
            root.SetValue(StackPanel.OrientationProperty, Orientation.Horizontal);

            FrameworkElementFactory box = new FrameworkElementFactory(typeof(Border));
            box.Name = "box";
            box.SetValue(WidthProperty, 18.0);
            box.SetValue(HeightProperty, 18.0);
            box.SetValue(Border.CornerRadiusProperty, new CornerRadius(5));
            box.SetValue(Border.BorderThicknessProperty, new Thickness(1));
            box.SetValue(Border.BorderBrushProperty, Theme.BorderStrongBrush);
            box.SetValue(Border.BackgroundProperty, Theme.SurfaceHoverBrush);
            box.SetValue(MarginProperty, new Thickness(0, 0, 9, 0));
            box.SetValue(VerticalAlignmentProperty, VerticalAlignment.Center);
            // 18 px 方块 + 1 px 描边落在半像素上会发糊，钉到设备像素四角才利。
            box.SetValue(SnapsToDevicePixelsProperty, true);

            FrameworkElementFactory tick = new FrameworkElementFactory(typeof(System.Windows.Shapes.Path));
            tick.Name = "tick";
            // 勾收小并略偏左下：撑满 16 px 会显得挤、发塑料。
            tick.SetValue(System.Windows.Shapes.Path.DataProperty,
                Geometry.Parse("M 5.3 9.4 L 7.9 12 L 12.9 6.6"));
            tick.SetValue(System.Windows.Shapes.Shape.StrokeProperty, Brushes.White);
            tick.SetValue(System.Windows.Shapes.Shape.StrokeThicknessProperty, 1.9);
            tick.SetValue(System.Windows.Shapes.Shape.StrokeStartLineCapProperty, PenLineCap.Round);
            tick.SetValue(System.Windows.Shapes.Shape.StrokeEndLineCapProperty, PenLineCap.Round);
            tick.SetValue(System.Windows.Shapes.Shape.StrokeLineJoinProperty, PenLineJoin.Round);
            // 这三行不能省：不钉住尺寸并关掉拉伸时，布局槽按几何包围盒收缩，
            // 而几何坐标是绝对坐标（从 5.3 起），勾就整体往右下漂、还小一圈。
            tick.SetValue(System.Windows.Shapes.Shape.StretchProperty, Stretch.None);
            tick.SetValue(WidthProperty, 18.0);
            tick.SetValue(HeightProperty, 18.0);
            tick.SetValue(VisibilityProperty, Visibility.Collapsed);
            tick.SetValue(HorizontalAlignmentProperty, HorizontalAlignment.Center);
            tick.SetValue(VerticalAlignmentProperty, VerticalAlignment.Center);
            box.AppendChild(tick);

            FrameworkElementFactory label = new FrameworkElementFactory(typeof(ContentPresenter));
            label.SetValue(VerticalAlignmentProperty, VerticalAlignment.Center);
            label.SetValue(TextBlock.ForegroundProperty, new TemplateBindingExtension(ForegroundProperty));

            root.AppendChild(box);
            root.AppendChild(label);
            template.VisualTree = root;

            Trigger hover = new Trigger { Property = IsMouseOverProperty, Value = true };
            Setter hoverBorder = new Setter(Border.BorderBrushProperty, Theme.TextSecondaryBrush);
            hoverBorder.TargetName = "box";
            hover.Setters.Add(hoverBorder);
            template.Triggers.Add(hover);

            Trigger checkedTrigger = new Trigger { Property = IsCheckedProperty, Value = true };
            Setter tickVisible = new Setter(VisibilityProperty, Visibility.Visible);
            tickVisible.TargetName = "tick";
            checkedTrigger.Setters.Add(tickVisible);
            Setter boxFill = new Setter(Border.BackgroundProperty, Theme.AccentGreenFillBrush);
            boxFill.TargetName = "box";
            checkedTrigger.Setters.Add(boxFill);
            Setter boxEdge = new Setter(Border.BorderBrushProperty, Theme.AccentGreenEdgeBrush);
            boxEdge.TargetName = "box";
            checkedTrigger.Setters.Add(boxEdge);
            template.Triggers.Add(checkedTrigger);

            Trigger focus = new Trigger { Property = IsKeyboardFocusedProperty, Value = true };
            Setter focusEdge = new Setter(Border.BorderBrushProperty, Theme.AccentGreenBrush);
            focusEdge.TargetName = "box";
            focus.Setters.Add(focusEdge);
            template.Triggers.Add(focus);

            Template = template;
        }
    }
}
