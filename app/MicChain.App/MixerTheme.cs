using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Markup;

namespace MicChain.App;

/// <summary>
/// The console's look: one accent for what others hear (OUT), ice blue for your own ears (MON),
/// warm orange for mute and unsaved changes, monospace micro-labels, slim lane faders. Loaded
/// per view into its own resources so <c>{ThemeResource}</c> follows the window's light, dark
/// and high-contrast themes without touching App.xaml.
/// </summary>
internal static class MixerTheme
{
    public const string Mono = "Cascadia Mono, Consolas, Courier New";

    public static ResourceDictionary Create() => (ResourceDictionary)XamlReader.Load(Xaml);

    /// <summary>A style from <paramref name="resources"/>, the dictionary <see cref="Create"/> made.</summary>
    public static Style Style(ResourceDictionary resources, string key) => (Style)resources[key];

    private const string Xaml = """
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
         <ResourceDictionary.ThemeDictionaries>
          <ResourceDictionary x:Key="Default">
           <SolidColorBrush x:Key="MixOutBrush" Color="#A6FF00"/>
           <SolidColorBrush x:Key="MixMonBrush" Color="#7DD3FC"/>
           <SolidColorBrush x:Key="MixOutTextBrush" Color="#A6FF00"/>
           <SolidColorBrush x:Key="MixMonTextBrush" Color="#7DD3FC"/>
           <SolidColorBrush x:Key="WarmBrush" Color="#FF8A3D"/>
           <SolidColorBrush x:Key="WarmTextBrush" Color="#FF8A3D"/>
           <SolidColorBrush x:Key="StripFillBrush" Color="#08FFFFFF"/>
           <SolidColorBrush x:Key="StripStrokeBrush" Color="#14FFFFFF"/>
           <SolidColorBrush x:Key="MeterTrackBrush" Color="#1AFFFFFF"/>
           <SolidColorBrush x:Key="FaderCapBrush" Color="#2B2E2C"/>
           <SolidColorBrush x:Key="FaderCapStrokeBrush" Color="#4DFFFFFF"/>
           <SolidColorBrush x:Key="SelectedStrokeBrush" Color="#A6FF00"/>
           <SolidColorBrush x:Key="OnWarmBrush" Color="#101210"/>
          </ResourceDictionary>
          <ResourceDictionary x:Key="Light">
           <SolidColorBrush x:Key="MixOutBrush" Color="#7FC400"/>
           <SolidColorBrush x:Key="MixMonBrush" Color="#38A9DB"/>
           <SolidColorBrush x:Key="MixOutTextBrush" Color="#3F7300"/>
           <SolidColorBrush x:Key="MixMonTextBrush" Color="#0B6E99"/>
           <SolidColorBrush x:Key="WarmBrush" Color="#FF8A3D"/>
           <SolidColorBrush x:Key="WarmTextBrush" Color="#B4500A"/>
           <SolidColorBrush x:Key="StripFillBrush" Color="#99FFFFFF"/>
           <SolidColorBrush x:Key="StripStrokeBrush" Color="#16000000"/>
           <SolidColorBrush x:Key="MeterTrackBrush" Color="#14000000"/>
           <SolidColorBrush x:Key="FaderCapBrush" Color="#FFFFFF"/>
           <SolidColorBrush x:Key="FaderCapStrokeBrush" Color="#59000000"/>
           <SolidColorBrush x:Key="SelectedStrokeBrush" Color="#3F7300"/>
           <SolidColorBrush x:Key="OnWarmBrush" Color="#101210"/>
          </ResourceDictionary>
          <ResourceDictionary x:Key="HighContrast">
           <SolidColorBrush x:Key="MixOutBrush" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="MixMonBrush" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="MixOutTextBrush" Color="{ThemeResource SystemColorWindowTextColor}"/>
           <SolidColorBrush x:Key="MixMonTextBrush" Color="{ThemeResource SystemColorWindowTextColor}"/>
           <SolidColorBrush x:Key="WarmBrush" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="WarmTextBrush" Color="{ThemeResource SystemColorWindowTextColor}"/>
           <SolidColorBrush x:Key="StripFillBrush" Color="{ThemeResource SystemColorWindowColor}"/>
           <SolidColorBrush x:Key="StripStrokeBrush" Color="{ThemeResource SystemColorWindowTextColor}"/>
           <SolidColorBrush x:Key="MeterTrackBrush" Color="{ThemeResource SystemColorWindowTextColor}"/>
           <SolidColorBrush x:Key="FaderCapBrush" Color="{ThemeResource SystemColorButtonFaceColor}"/>
           <SolidColorBrush x:Key="FaderCapStrokeBrush" Color="{ThemeResource SystemColorButtonTextColor}"/>
           <SolidColorBrush x:Key="SelectedStrokeBrush" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="OnWarmBrush" Color="{ThemeResource SystemColorHighlightTextColor}"/>
          </ResourceDictionary>
         </ResourceDictionary.ThemeDictionaries>

         <!-- Monospace micro-labels: OUT, MON, MIC, PRESET. -->
         <Style x:Key="MicroLabelStyle" TargetType="TextBlock">
          <Setter Property="FontFamily" Value="Cascadia Mono, Consolas, Courier New"/>
          <Setter Property="FontSize" Value="10"/>
          <Setter Property="CharacterSpacing" Value="60"/>
          <Setter Property="Foreground" Value="{ThemeResource TextFillColorSecondaryBrush}"/>
          <Setter Property="TextLineBounds" Value="Tight"/>
          <Setter Property="VerticalAlignment" Value="Center"/>
         </Style>
         <Style x:Key="OutLabelStyle" TargetType="TextBlock" BasedOn="{StaticResource MicroLabelStyle}">
          <Setter Property="Foreground" Value="{ThemeResource MixOutTextBrush}"/>
         </Style>
         <Style x:Key="MonLabelStyle" TargetType="TextBlock" BasedOn="{StaticResource MicroLabelStyle}">
          <Setter Property="Foreground" Value="{ThemeResource MixMonTextBrush}"/>
         </Style>
         <Style x:Key="WarmTextStyle" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
          <Setter Property="Foreground" Value="{ThemeResource WarmTextBrush}"/>
         </Style>
         <Style x:Key="WarmMicroStyle" TargetType="TextBlock" BasedOn="{StaticResource MicroLabelStyle}">
          <Setter Property="Foreground" Value="{ThemeResource WarmTextBrush}"/>
         </Style>
         <Style x:Key="AccentTextStyle" TargetType="TextBlock" BasedOn="{StaticResource CaptionTextBlockStyle}">
          <Setter Property="Foreground" Value="{ThemeResource MixOutTextBrush}"/>
         </Style>
         <!-- Meters: a faint track and a fill in the mix's colour. -->
         <Style x:Key="MeterTrackStyle" TargetType="Border">
          <Setter Property="Background" Value="{ThemeResource MeterTrackBrush}"/>
          <Setter Property="CornerRadius" Value="1"/>
         </Style>
         <Style x:Key="OutFillStyle" TargetType="Border">
          <Setter Property="Background" Value="{ThemeResource MixOutBrush}"/>
          <Setter Property="CornerRadius" Value="1"/>
         </Style>
         <Style x:Key="MonFillStyle" TargetType="Border">
          <Setter Property="Background" Value="{ThemeResource MixMonBrush}"/>
          <Setter Property="CornerRadius" Value="1"/>
         </Style>
         <!-- Legend squares and the unsaved-changes dot. -->
         <Style x:Key="OutSwatchStyle" TargetType="Border">
          <Setter Property="Width" Value="8"/><Setter Property="Height" Value="8"/><Setter Property="CornerRadius" Value="1"/>
          <Setter Property="Background" Value="{ThemeResource MixOutBrush}"/>
         </Style>
         <Style x:Key="MonSwatchStyle" TargetType="Border" BasedOn="{StaticResource OutSwatchStyle}">
          <Setter Property="Background" Value="{ThemeResource MixMonBrush}"/>
         </Style>
         <Style x:Key="DirtyDotStyle" TargetType="Border">
          <Setter Property="Width" Value="7"/><Setter Property="Height" Value="7"/><Setter Property="CornerRadius" Value="3.5"/>
          <Setter Property="Background" Value="{ThemeResource WarmBrush}"/>
         </Style>
         <!-- A console strip: a faint panel; the selected one has an accent outline. -->
         <Style x:Key="StripStyle" TargetType="Border">
          <Setter Property="CornerRadius" Value="10"/>
          <Setter Property="BorderThickness" Value="1"/>
          <Setter Property="Background" Value="{ThemeResource StripFillBrush}"/>
          <Setter Property="BorderBrush" Value="{ThemeResource StripStrokeBrush}"/>
         </Style>
         <Style x:Key="SelectedStripStyle" TargetType="Border" BasedOn="{StaticResource StripStyle}">
          <Setter Property="BorderBrush" Value="{ThemeResource SelectedStrokeBrush}"/>
         </Style>
         <Style x:Key="TagStyle" TargetType="Border">
          <Setter Property="Width" Value="30"/><Setter Property="Height" Value="30"/><Setter Property="CornerRadius" Value="6"/>
          <Setter Property="BorderThickness" Value="1"/>
          <Setter Property="BorderBrush" Value="{ThemeResource StripStrokeBrush}"/>
          <Setter Property="Background" Value="{ThemeResource MeterTrackBrush}"/>
         </Style>
         <Style x:Key="TagTextStyle" TargetType="TextBlock" BasedOn="{StaticResource MicroLabelStyle}">
          <Setter Property="Foreground" Value="{ThemeResource TextFillColorPrimaryBrush}"/>
          <Setter Property="HorizontalAlignment" Value="Center"/>
          <Setter Property="CharacterSpacing" Value="20"/>
         </Style>
         <Style x:Key="ReadoutTextStyle" TargetType="TextBlock">
          <Setter Property="FontFamily" Value="Cascadia Mono, Consolas, Courier New"/>
          <Setter Property="FontSize" Value="12"/>
          <Setter Property="Foreground" Value="{ThemeResource TextFillColorPrimaryBrush}"/>
         </Style>

         <!-- A level you can click and type: plain mono digits until focused. -->
         <Style x:Key="ReadoutBoxStyle" TargetType="TextBox" BasedOn="{StaticResource DefaultTextBoxStyle}">
          <Setter Property="FontFamily" Value="Cascadia Mono, Consolas, Courier New"/>
          <Setter Property="FontSize" Value="12"/>
          <Setter Property="MinWidth" Value="0"/>
          <Setter Property="MinHeight" Value="0"/>
          <Setter Property="Height" Value="22"/>
          <Setter Property="Padding" Value="0,2,0,0"/>
          <Setter Property="TextAlignment" Value="Center"/>
          <Setter Property="BorderThickness" Value="0"/>
          <Setter Property="Background" Value="Transparent"/>
          <Setter Property="CornerRadius" Value="4"/>
         </Style>

         <!-- Small square strip buttons: M, FX, ···. -->
         <Style x:Key="StripButtonStyle" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
          <Setter Property="MinWidth" Value="0"/>
          <Setter Property="Height" Value="26"/>
          <Setter Property="Padding" Value="0"/>
          <Setter Property="CornerRadius" Value="5"/>
          <Setter Property="FontFamily" Value="Cascadia Mono, Consolas, Courier New"/>
          <Setter Property="FontSize" Value="11"/>
          <Setter Property="Background" Value="{ThemeResource StripFillBrush}"/>
          <Setter Property="BorderBrush" Value="{ThemeResource StripStrokeBrush}"/>
          <Setter Property="HorizontalAlignment" Value="Stretch"/>
         </Style>
         <Style x:Key="StripAccentButtonStyle" TargetType="Button" BasedOn="{StaticResource StripButtonStyle}">
          <Setter Property="Foreground" Value="{ThemeResource MixOutTextBrush}"/>
         </Style>
         <Style x:Key="StripToggleStyle" TargetType="ToggleButton" BasedOn="{StaticResource DefaultToggleButtonStyle}">
          <Setter Property="MinWidth" Value="0"/>
          <Setter Property="Height" Value="26"/>
          <Setter Property="Padding" Value="0"/>
          <Setter Property="CornerRadius" Value="5"/>
          <Setter Property="FontFamily" Value="Cascadia Mono, Consolas, Courier New"/>
          <Setter Property="FontSize" Value="11"/>
          <Setter Property="Background" Value="{ThemeResource StripFillBrush}"/>
          <Setter Property="BorderBrush" Value="{ThemeResource StripStrokeBrush}"/>
          <Setter Property="HorizontalAlignment" Value="Stretch"/>
         </Style>

         <!-- A lane fader: native Slider drag, keys and automation; the fill below the cap is the level. -->
         <Style x:Key="LaneFaderStyle" TargetType="Slider">
          <Setter Property="Orientation" Value="Vertical"/>
          <Setter Property="Width" Value="28"/>
          <Setter Property="Minimum" Value="0"/>
          <Setter Property="Maximum" Value="100"/>
          <Setter Property="Foreground" Value="{ThemeResource MixOutBrush}"/>
          <Setter Property="UseSystemFocusVisuals" Value="True"/>
          <Setter Property="IsThumbToolTipEnabled" Value="False"/>
          <Setter Property="Template">
           <Setter.Value>
            <ControlTemplate TargetType="Slider">
             <Grid x:Name="SliderContainer" Background="Transparent">
              <Grid x:Name="VerticalTemplate" Background="Transparent">
               <Grid.RowDefinitions>
                <RowDefinition Height="*"/>
                <RowDefinition Height="Auto"/>
                <RowDefinition Height="Auto"/>
               </Grid.RowDefinitions>
               <Rectangle x:Name="VerticalTrackRect" Grid.RowSpan="3" Width="2" Margin="0,7,0,0" Fill="{ThemeResource MeterTrackBrush}"/>
               <Rectangle x:Name="VerticalDecreaseRect" Grid.Row="2" Width="2" Fill="{TemplateBinding Foreground}"/>
               <Thumb x:Name="VerticalThumb" Grid.Row="1" Height="14" Width="26" Foreground="{TemplateBinding Foreground}" AutomationProperties.AccessibilityView="Raw">
                <Thumb.Template>
                 <ControlTemplate TargetType="Thumb">
                  <Grid Background="Transparent">
                   <Border CornerRadius="3" Background="{ThemeResource FaderCapBrush}" BorderBrush="{ThemeResource FaderCapStrokeBrush}" BorderThickness="1"/>
                   <Border Margin="4,0" Height="2" Background="{TemplateBinding Foreground}"/>
                  </Grid>
                 </ControlTemplate>
                </Thumb.Template>
               </Thumb>
              </Grid>
             </Grid>
            </ControlTemplate>
           </Setter.Value>
          </Setter>
         </Style>
         <Style x:Key="LaneMonitorFaderStyle" TargetType="Slider" BasedOn="{StaticResource LaneFaderStyle}">
          <Setter Property="Foreground" Value="{ThemeResource MixMonBrush}"/>
         </Style>
        </ResourceDictionary>
        """;

    /// <summary>Checked colours for a strip's M button: filled warm orange, dark glyph.</summary>
    public static ResourceDictionary MuteColors() => (ResourceDictionary)XamlReader.Load("""
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
         <ResourceDictionary.ThemeDictionaries>
          <ResourceDictionary x:Key="Default">
           <SolidColorBrush x:Key="ToggleButtonBackgroundChecked" Color="#FF8A3D"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPointerOver" Color="#FFA266"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPressed" Color="#E07530"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundChecked" Color="#101210"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPointerOver" Color="#101210"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPressed" Color="#101210"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushChecked" Color="#FF8A3D"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPointerOver" Color="#FFA266"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPressed" Color="#E07530"/>
          </ResourceDictionary>
          <ResourceDictionary x:Key="Light">
           <SolidColorBrush x:Key="ToggleButtonBackgroundChecked" Color="#FF8A3D"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPointerOver" Color="#FF9C57"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPressed" Color="#E07530"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundChecked" Color="#101210"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPointerOver" Color="#101210"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPressed" Color="#101210"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushChecked" Color="#E07530"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPointerOver" Color="#E07530"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPressed" Color="#C2570C"/>
          </ResourceDictionary>
          <ResourceDictionary x:Key="HighContrast">
           <SolidColorBrush x:Key="ToggleButtonBackgroundChecked" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPointerOver" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPressed" Color="{ThemeResource SystemColorHighlightColor}"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundChecked" Color="{ThemeResource SystemColorHighlightTextColor}"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
           <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPressed" Color="{ThemeResource SystemColorHighlightTextColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushChecked" Color="{ThemeResource SystemColorHighlightTextColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
           <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPressed" Color="{ThemeResource SystemColorHighlightTextColor}"/>
          </ResourceDictionary>
         </ResourceDictionary.ThemeDictionaries>
        </ResourceDictionary>
        """);
}
