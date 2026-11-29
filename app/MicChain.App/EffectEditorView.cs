using MicChain.EngineClient;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>Native graphical editor for the actual built-in chain parameters.</summary>
internal sealed class EffectEditorView : UserControl
{
    private EffectConfig _value;
    private readonly Action<EffectConfig> _changed;
    private const double MinPlot=160,MaxPlot=480,PlotTop=12,PlotBottom=24,PlotLeft=36,PlotRight=12;
    private const double NodeRadius=8,HitRadius=14;
    private readonly Canvas _plot=new() { Height=180,MinWidth=120,Background=new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
    private readonly TextBlock _description=TextStyles.Text("",TextStyles.SecondaryCaption,wrap:true);
    private readonly Grid _parameters=new() { ColumnSpacing=24,RowSpacing=16,HorizontalAlignment=HorizontalAlignment.Left };
    private readonly List<Action<EffectConfig>> _refresh=[];
    private readonly List<NumberBox> _numbers=[];
    private readonly ToggleSwitch _enabled=new() { OnContent="On",OffContent="Bypassed",MinWidth=0,VerticalAlignment=VerticalAlignment.Center };
    private readonly TextBlock _plotTitle=TextStyles.Text("",TextStyles.BodyStrong);
    private double? _viewport;
    private int _columns;
    private bool _updating;
    private bool _dragging;
    private double? _activeSampleRate;
    private readonly string _label;
    private bool _highContrast;

    // Multi-band EQ state. `_band` is the selected band, kept across updates.
    private int _band=-1;
    private int _dragBand=-1;
    private long _lastPressTicks;
    private Point _lastPress;
    private Action<double>? _layoutBandBar;

    /// <summary>One color per band position, readable on the light and dark plot.</summary>
    private static readonly Windows.UI.Color[] BandColors=
    [
        Windows.UI.Color.FromArgb(255,255,107,107), Windows.UI.Color.FromArgb(255,255,170,64),
        Windows.UI.Color.FromArgb(255,240,214,64),  Windows.UI.Color.FromArgb(255,96,214,120),
        Windows.UI.Color.FromArgb(255,64,200,190),  Windows.UI.Color.FromArgb(255,90,169,255),
        Windows.UI.Color.FromArgb(255,167,139,250), Windows.UI.Color.FromArgb(255,244,114,182),
    ];
    private static readonly (EqShape Shape,string Name)[] Shapes=
    [
        (EqShape.Bell,"Bell"),(EqShape.LowShelf,"Low shelf"),(EqShape.HighShelf,"High shelf"),
        (EqShape.LowCut,"Low cut"),(EqShape.HighCut,"High cut"),(EqShape.Notch,"Notch"),
    ];

    public void SetHighContrast(bool highContrast)
    {_highContrast=highContrast;Draw();}

    public EffectEditorView(EffectConfig value,string label,Action<EffectConfig> changed,double? sampleRate)
    {
        _value=value; _label=label; _changed=changed; _activeSampleRate=sampleRate;
        HorizontalContentAlignment=HorizontalAlignment.Stretch;
        // Top-aligned: a scroll viewer would otherwise stretch the editor to the
        // viewport, hiding how much height the graph can take (FitPlot).
        VerticalAlignment=VerticalAlignment.Top;
        var body=new StackPanel {Spacing=12};
        // One toolbar row: what the graph shows, then on/off and reset.
        var header=new Grid {ColumnSpacing=12};
        header.ColumnDefinitions.Add(new(){Width=new(1,GridUnitType.Star)});
        header.ColumnDefinitions.Add(new(){Width=GridLength.Auto});
        header.ColumnDefinitions.Add(new(){Width=GridLength.Auto});
        _plotTitle.VerticalAlignment=VerticalAlignment.Center;
        header.Children.Add(_plotTitle);
        header.Children.Add(_enabled);Grid.SetColumn(_enabled,1);
        var reset=new Button {Content="Reset",VerticalAlignment=VerticalAlignment.Center};
        AutomationProperties.SetName(reset,$"Reset {label}");
        reset.Click+=(_,_)=>
        {
            _band=-1;
            Change(new EffectConfig {Kind=value.Kind,Enabled=_value.Enabled,
                FrequencyHz=value.Kind==EffectKind.Equalizer?1000:80,ThresholdDb=value.Kind==EffectKind.Compressor?-18:-45,
                Bands=value.Kind==EffectKind.Equalizer?[]:null});
        };
        header.Children.Add(reset);Grid.SetColumn(reset,2);body.Children.Add(header);
        body.Children.Add(_plot);body.Children.Add(_description);
        AutomationProperties.SetName(_enabled,$"{label} enabled");
        _enabled.Toggled+=(_,_)=>{if(!_updating){Change(_value with {Enabled=_enabled.IsOn});}};
        AutomationProperties.SetAutomationId(_plot,"EffectResponsePlot");
        AutomationProperties.SetAutomationId(_plotTitle,"EffectResponseTitle");
        _plot.SizeChanged+=(_,_)=>Draw();
        ActualThemeChanged+=(_,_)=>Draw();
        _plot.PointerPressed+=(_,e)=>
        {
            var point=e.GetCurrentPoint(_plot);
            if(IsEq){PressEq(e,point);return;}
            if(!point.Properties.IsLeftButtonPressed){return;}
            _dragging=_plot.CapturePointer(e.Pointer); EditAt(point.Position);e.Handled=true;
        };
        _plot.PointerMoved+=(_,e)=>
        {
            if(_dragging){EditAt(e.GetCurrentPoint(_plot).Position);e.Handled=true;}
        };
        _plot.PointerReleased+=(_,e)=>{_dragging=false;_dragBand=-1;_plot.ReleasePointerCapture(e.Pointer);};
        _plot.PointerCaptureLost+=(_,_)=>{_dragging=false;_dragBand=-1;};
        _plot.PointerWheelChanged+=(_,e)=>
        {
            if(!IsEq){return;}
            var point=e.GetCurrentPoint(_plot);
            // Only over a band (or while dragging one), so the pane still scrolls elsewhere.
            var band=_dragBand>=0?_dragBand:HitBand(point.Position);
            if(band<0){return;}
            _band=band;
            var factor=Math.Pow(1.15,point.Properties.MouseWheelDelta/120.0);
            Change(WithBand(_value,band,b=>b with{Q=(float)Math.Clamp(Math.Round(b.Q*factor,3),EqLimits.MinQ,EqLimits.MaxQ)}));
            e.Handled=true;
        };
        _parameters.Margin=new(0,4,0,0);
        body.Children.Add(_parameters);
        switch(value.Kind)
        {
            case EffectKind.Gain: Add("Gain (dB)",v=>v.GainDb,-60,24,0.1,false,(v,n)=>v with{GainDb=n});break;
            case EffectKind.HighPass:
                Add("Frequency (Hz)",v=>v.FrequencyHz,20,20000,1,true,(v,n)=>v with{FrequencyHz=n});
                Add("Q",v=>v.Q,0.1,20,0.01,true,(v,n)=>v with{Q=n});
                break;
            case EffectKind.Equalizer:
                body.Children.Insert(body.Children.IndexOf(_parameters),BandBar());
                var frequency=Add("Frequency (Hz)",v=>Band(v)?.FrequencyHz??1000,20,20000,1,true,(v,n)=>WithBand(v,_band,b=>b with{FrequencyHz=n}));
                var gain=Add("Gain (dB)",v=>Band(v)?.GainDb??0,-EqLimits.MaxGainDb,EqLimits.MaxGainDb,0.1,false,(v,n)=>WithBand(v,_band,b=>b with{GainDb=n}));
                var q=Add("Q",v=>Band(v)?.Q??1,EqLimits.MinQ,EqLimits.MaxQ,0.01,true,(v,n)=>WithBand(v,_band,b=>b with{Q=n}));
                _refresh.Add(v=>
                {
                    var band=Band(v);
                    frequency(band is not null);q(band is not null);
                    gain(band is {HasGain:true});
                });
                break;
            case EffectKind.Gate:
            case EffectKind.Compressor:
                Add("Threshold (dB)",v=>v.ThresholdDb,-100,0,0.1,false,(v,n)=>v with{ThresholdDb=n});
                if(value.Kind==EffectKind.Compressor)
                {
                    Add("Ratio",v=>v.Ratio,1,20,0.1,true,(v,n)=>v with{Ratio=n});
                    Add("Makeup gain (dB)",v=>v.GainDb,-60,24,0.1,false,(v,n)=>v with{GainDb=n});
                }
                Add("Attack (ms)",v=>v.AttackMs,0.1,200,0.1,true,(v,n)=>v with{AttackMs=n});
                Add("Release (ms)",v=>v.ReleaseMs,5,2000,1,true,(v,n)=>v with{ReleaseMs=n});break;
            case EffectKind.Limiter:
                Add("Sample ceiling (dB)",v=>v.CeilingDb,-24,0,0.1,false,(v,n)=>v with{CeilingDb=n});
                Add("Release (ms)",v=>v.ReleaseMs,5,2000,1,true,(v,n)=>v with{ReleaseMs=n});break;
        }
        SizeChanged+=(_,e)=>{if(Math.Abs(e.NewSize.Width-e.PreviousSize.Width)>0.5){Reflow();}FitPlot();};
        Content=body;Show(value);
    }

    /// <summary>
    /// The graph takes the height the pane has left after the controls,
    /// within limits, so tall windows show a bigger graph instead of empty space.
    /// </summary>
    public void FitHeight(double viewport){_viewport=viewport;FitPlot();}
    private void FitPlot()
    {
        if(_viewport is not {} viewport || ActualHeight<=0){return;}
        var rest=ActualHeight-_plot.Height;
        var target=Math.Clamp(Math.Floor(viewport-rest),MinPlot,MaxPlot);
        if(Math.Abs(target-_plot.Height)>2){_plot.Height=target;}
    }

    public void SetSampleRate(double? sampleRate){_activeSampleRate=sampleRate;Draw();}
    public void Show(EffectConfig value)
    {
        _updating=true;
        try
        {
            _value=value;
            if(IsEq)
            {
                var count=Bands(value).Count;
                _band=count==0?-1:Math.Clamp(_band<0?0:_band,0,count-1);
            }
            _enabled.IsOn=value.Enabled;foreach(var refresh in _refresh){refresh(value);}
        }
        finally {_updating=false;}
        Draw();
    }
    private void Change(EffectConfig value){Show(value);_changed(value);}

    /// <summary>Adds a labelled slider and number field; returns a setter that enables or disables both.</summary>
    private Action<bool> Add(string label,Func<EffectConfig,float> read,double min,double max,double step,bool logarithmic,Func<EffectConfig,float,EffectConfig> update)
    {
        var panel=new StackPanel {Spacing=4};
        panel.Children.Add(TextStyles.Text(label,TextStyles.Body));
        var row=new Grid {ColumnSpacing=12};row.ColumnDefinitions.Add(new(){Width=new(1,GridUnitType.Star)});row.ColumnDefinitions.Add(new(){Width=GridLength.Auto});
        var slider=new Slider {Minimum=0,Maximum=1,StepFrequency=0.001,SmallChange=0.01,MinWidth=36,VerticalAlignment=VerticalAlignment.Center};
        var number=new NumberBox {Minimum=min,Maximum=max,Value=read(_value),SmallChange=step,Width=132,
            NumberFormatter=new Windows.Globalization.NumberFormatting.DecimalFormatter {IntegerDigits=1,FractionDigits=label=="Q"?3:1},
            SpinButtonPlacementMode=NumberBoxSpinButtonPlacementMode.Inline};
        _numbers.Add(number);
        AutomationProperties.SetName(number,$"{_label} {label}");
        AutomationProperties.SetName(slider,$"{_label} {label} slider");
        AutomationProperties.SetHelpText(slider,logarithmic?"Logarithmic scale. The adjacent number field provides an exact value.":"The adjacent number field provides an exact value.");
        row.Children.Add(slider);row.Children.Add(number);Grid.SetColumn(number,1);panel.Children.Add(row);
        _parameters.Children.Add(panel);
        _refresh.Add(value=>
        {
            number.Value=read(value);slider.Value=EffectResponse.ToSlider(read(value),min,max,logarithmic);
            AutomationProperties.SetItemStatus(slider,$"{read(value):0.##} {label}");
        });
        slider.ValueChanged+=(_,_)=>
        {
            if(_updating){return;}
            var value=EffectResponse.FromSlider(slider.Value,min,max,logarithmic);
            value=Math.Clamp(Math.Round(value/step)*step,min,max);
            Change(update(_value,(float)value));
        };
        number.ValueChanged+=(_,_)=>
        {
            if(!_updating && double.IsFinite(number.Value)){Change(update(_value,(float)number.Value));}
        };
        return enabled=>{slider.IsEnabled=number.IsEnabled=enabled;panel.Opacity=enabled?1:0.5;};
    }
    /// <summary>One to three parameter columns by width; each at most 520 px, so sliders stay a usable length.</summary>
    private void Reflow()
    {
        const double maxColumn=520,gap=24;
        var width=ActualWidth;
        var count=_parameters.Children.Count;
        var columns=Math.Max(1,Math.Min(count,width>=1100?3:width>=560?2:1));
        var narrow=width<260;
        _layoutBandBar?.Invoke(width);
        foreach(var number in _numbers)
        {number.Width=narrow?88:132;number.SpinButtonPlacementMode=narrow?NumberBoxSpinButtonPlacementMode.Hidden:NumberBoxSpinButtonPlacementMode.Inline;}
        _parameters.Width=Math.Min(width,columns*maxColumn+(columns-1)*gap);
        if(columns==_columns){return;}
        _columns=columns;
        _parameters.ColumnDefinitions.Clear();_parameters.RowDefinitions.Clear();
        for(var c=0;c<columns;c++){_parameters.ColumnDefinitions.Add(new(){Width=new(1,GridUnitType.Star)});}
        for(var r=0;r<(count+columns-1)/columns;r++){_parameters.RowDefinitions.Add(new(){Height=GridLength.Auto});}
        for(var index=0;index<count;index++)
        {Grid.SetRow((FrameworkElement)_parameters.Children[index],index/columns);Grid.SetColumn((FrameworkElement)_parameters.Children[index],index%columns);}
    }

    // ---- Multi-band EQ ---------------------------------------------------

    private bool IsEq => _value.Kind==EffectKind.Equalizer;

    /// <summary>Bands as the editor edits them: older single-bell settings become one band, clamped to the band limits.</summary>
    private static IReadOnlyList<EqBand> Bands(EffectConfig value) =>
        value.Bands ?? value.EffectiveBands().Select(b=>b with
        {
            GainDb=Math.Clamp(b.GainDb,-EqLimits.MaxGainDb,EqLimits.MaxGainDb),
            Q=Math.Clamp(b.Q,EqLimits.MinQ,EqLimits.MaxQ),
        }).ToArray();

    private EqBand? Band(EffectConfig value)
    {
        var bands=Bands(value);
        return _band>=0 && _band<bands.Count ? bands[_band] : null;
    }

    private static EffectConfig WithBand(EffectConfig value,int index,Func<EqBand,EqBand> edit)
    {
        var bands=Bands(value).ToArray();
        if(index<0 || index>=bands.Length){return value;}
        bands[index]=edit(bands[index]);
        return value with{Bands=bands};
    }

    private void AddBand(double hz,double gainDb)
    {
        var bands=Bands(_value);
        if(bands.Count>=EqLimits.MaxBands){return;}
        var band=new EqBand {Shape=EqShape.Bell,FrequencyHz=(float)Math.Round(Math.Clamp(hz,20,20000)),
            GainDb=(float)Math.Round(Math.Clamp(gainDb,-EqLimits.MaxGainDb,EqLimits.MaxGainDb),1),Q=1};
        _band=bands.Count;
        Change(_value with{Bands=(EqBand[])[..bands,band]});
    }

    private void RemoveBand(int index)
    {
        var bands=Bands(_value).ToList();
        if(index<0 || index>=bands.Count){return;}
        bands.RemoveAt(index);
        _band=Math.Min(index,bands.Count-1);
        Change(_value with{Bands=bands});
    }

    private double NodeX(EqBand band)=>PlotLeft+EffectResponse.ToSlider(Math.Clamp(band.FrequencyHz,20,MaxHz),20,MaxHz,true)*(_plot.ActualWidth-PlotLeft-PlotRight);
    private double NodeY(EqBand band)
    {
        // Cut and notch bands have no gain: they sit on the curve at their frequency.
        var db=band.HasGain?band.GainDb:EffectResponse.FrequencyDb(_value,band.FrequencyHz,_activeSampleRate??48000);
        var height=Math.Max(40,_plot.ActualHeight-PlotTop-PlotBottom);
        return PlotTop+(EqLimits.MaxGainDb-Math.Clamp(db,-EqLimits.MaxGainDb,EqLimits.MaxGainDb))/(2*EqLimits.MaxGainDb)*height;
    }

    /// <summary>The band whose node is under <paramref name="point"/>, nearest first; -1 for none.</summary>
    private int HitBand(Point point)
    {
        var bands=Bands(_value);
        int best=-1;double bestDistance=HitRadius;
        for(var i=bands.Count-1;i>=0;i--)
        {
            var distance=Math.Sqrt(Math.Pow(point.X-NodeX(bands[i]),2)+Math.Pow(point.Y-NodeY(bands[i]),2));
            if(distance<bestDistance || (i==_band && distance<=bestDistance)){best=i;bestDistance=distance;}
        }
        return best;
    }

    private void PressEq(PointerRoutedEventArgs e,Microsoft.UI.Input.PointerPoint point)
    {
        var position=point.Position;
        var hit=HitBand(position);
        if(point.Properties.IsRightButtonPressed)
        {
            if(hit>=0){_band=hit;Show(_value);BandMenu(hit).ShowAt(_plot,position);}
            e.Handled=true;return;
        }
        if(!point.Properties.IsLeftButtonPressed){return;}
        var now=Environment.TickCount64;
        var doubleClick=now-_lastPressTicks<450 && Math.Abs(position.X-_lastPress.X)<6 && Math.Abs(position.Y-_lastPress.Y)<6;
        _lastPressTicks=doubleClick?0:now;_lastPress=position;
        if(hit<0 && doubleClick && Bands(_value).Count<EqLimits.MaxBands)
        {
            var (hz,db)=PlotValue(position);
            AddBand(hz,db);
            hit=_band;
        }
        if(hit>=0)
        {
            if(hit!=_band){_band=hit;Show(_value);}
            _dragBand=hit;
            _dragging=_plot.CapturePointer(e.Pointer);
        }
        e.Handled=true;
    }

    private (double Hz,double Db) PlotValue(Point point)
    {
        var x=Math.Clamp((point.X-PlotLeft)/(_plot.ActualWidth-PlotLeft-PlotRight),0,1);
        var y=Math.Clamp((point.Y-PlotTop)/(_plot.ActualHeight-PlotTop-PlotBottom),0,1);
        return (EffectResponse.FromSlider(x,20,MaxHz,true),EqLimits.MaxGainDb-y*2*EqLimits.MaxGainDb);
    }

    private MenuFlyout BandMenu(int index)
    {
        var band=Bands(_value)[index];
        var menu=new MenuFlyout();
        foreach(var (shape,name) in Shapes)
        {
            var item=new RadioMenuFlyoutItem {Text=name,GroupName="EqShape",IsChecked=band.Shape==shape};
            item.Click+=(_,_)=>Change(WithBand(_value,index,b=>b with{Shape=shape}));
            menu.Items.Add(item);
        }
        menu.Items.Add(new MenuFlyoutSeparator());
        var bypass=new ToggleMenuFlyoutItem {Text="Bypass band",IsChecked=!band.Enabled};
        bypass.Click+=(_,_)=>Change(WithBand(_value,index,b=>b with{Enabled=!b.Enabled}));
        menu.Items.Add(bypass);
        var remove=new MenuFlyoutItem {Text="Delete band"};
        remove.Click+=(_,_)=>RemoveBand(index);
        menu.Items.Add(remove);
        return menu;
    }

    /// <summary>Keyboard-reachable band controls: which band, its shape, bypass, add and delete.</summary>
    private Grid BandBar()
    {
        var bar=new Grid {ColumnSpacing=8,RowSpacing=8};
        for(var i=0;i<5;i++){bar.ColumnDefinitions.Add(new(){Width=GridLength.Auto});}
        for(var i=0;i<3;i++){bar.RowDefinitions.Add(new(){Height=GridLength.Auto});}
        var bandPicker=new ComboBox {MinWidth=104,VerticalAlignment=VerticalAlignment.Center};
        AutomationProperties.SetName(bandPicker,$"{_label} band");AutomationProperties.SetAutomationId(bandPicker,"EqBandPicker");
        var shapePicker=new ComboBox {MinWidth=128,VerticalAlignment=VerticalAlignment.Center};
        foreach(var (_,name) in Shapes){shapePicker.Items.Add(name);}
        AutomationProperties.SetName(shapePicker,$"{_label} band shape");AutomationProperties.SetAutomationId(shapePicker,"EqBandShape");
        var bandOn=new ToggleSwitch {OnContent="Band on",OffContent="Band off",MinWidth=0,VerticalAlignment=VerticalAlignment.Center};
        AutomationProperties.SetName(bandOn,$"{_label} band enabled");
        var add=new Button {Content="Add band",VerticalAlignment=VerticalAlignment.Center};
        var remove=new Button {Content="Delete band",VerticalAlignment=VerticalAlignment.Center};
        AutomationProperties.SetName(add,$"Add {_label} band");
        AutomationProperties.SetName(remove,$"Delete {_label} band");
        FrameworkElement[] controls=[bandPicker,shapePicker,bandOn,add,remove];
        foreach(var control in controls){bar.Children.Add(control);}
        // One row when it fits, else wrap: pickers / toggle / buttons, so nothing scrolls sideways.
        _layoutBandBar=width=>
        {
            (int Row,int Column)[] cells=width>=640?[(0,0),(0,1),(0,2),(0,3),(0,4)]
                :width>=420?[(0,0),(0,1),(0,2),(1,0),(1,1)]
                :[(0,0),(0,1),(1,0),(2,0),(2,1)];
            for(var i=0;i<controls.Length;i++){Grid.SetRow(controls[i],cells[i].Row);Grid.SetColumn(controls[i],cells[i].Column);}
            Grid.SetColumnSpan(bandOn,width>=420?1:2);
        };
        _layoutBandBar(640);

        _refresh.Add(v=>
        {
            var bands=Bands(v);
            if(bandPicker.Items.Count!=bands.Count)
            {
                bandPicker.Items.Clear();
                for(var i=0;i<bands.Count;i++){bandPicker.Items.Add($"Band {i+1}");}
            }
            bandPicker.SelectedIndex=_band;
            bandPicker.IsEnabled=bands.Count>0;
            var band=Band(v);
            shapePicker.SelectedIndex=band is null?-1:Array.FindIndex(Shapes,s=>s.Shape==band.Shape);
            shapePicker.IsEnabled=bandOn.IsEnabled=remove.IsEnabled=band is not null;
            bandOn.IsOn=band?.Enabled??false;
            add.IsEnabled=bands.Count<EqLimits.MaxBands;
        });
        bandPicker.SelectionChanged+=(_,_)=>{if(!_updating && bandPicker.SelectedIndex>=0){_band=bandPicker.SelectedIndex;Show(_value);}};
        shapePicker.SelectionChanged+=(_,_)=>
        {
            if(_updating || shapePicker.SelectedIndex<0){return;}
            var shape=Shapes[shapePicker.SelectedIndex].Shape;
            Change(WithBand(_value,_band,b=>b with{Shape=shape}));
        };
        bandOn.Toggled+=(_,_)=>{if(!_updating){Change(WithBand(_value,_band,b=>b with{Enabled=bandOn.IsOn}));}};
        add.Click+=(_,_)=>
        {
            // Put a new band where there is room: the widest gap between existing bands.
            var used=Bands(_value).Select(b=>Math.Log10(b.FrequencyHz)).Append(Math.Log10(20)).Append(Math.Log10(MaxHz)).Order().ToArray();
            var (low,high)=used.Zip(used.Skip(1)).MaxBy(gap=>gap.Second-gap.First);
            AddBand(Math.Pow(10,(low+high)/2),0);
        };
        remove.Click+=(_,_)=>RemoveBand(_band);
        return bar;
    }

    // ---- Graph -----------------------------------------------------------

    private bool Filter => _value.Kind is EffectKind.HighPass or EffectKind.Equalizer;
    private void EditAt(Point point)
    {
        if(_plot.ActualWidth<=56){return;}
        var x=Math.Clamp((point.X-PlotLeft)/(_plot.ActualWidth-PlotLeft-PlotRight),0,1);
        var y=Math.Clamp((point.Y-PlotTop)/(_plot.ActualHeight-PlotTop-PlotBottom),0,1);
        if(IsEq)
        {
            if(_dragBand<0){return;}
            var (hz,db)=PlotValue(point);
            Change(WithBand(_value,_dragBand,b=>b with
            {
                FrequencyHz=(float)Math.Round(hz,hz<1000?1:0),
                GainDb=b.HasGain?(float)Math.Round(db,1):b.GainDb,
            }));
        }
        else if(Filter){Change(_value with{FrequencyHz=(float)EffectResponse.FromSlider(x,20,MaxHz,true)});}
        else if(_value.Kind==EffectKind.Gain){Change(_value with{GainDb=(float)Math.Clamp(24-y*84,-60,24)});}
        else if(_value.Kind==EffectKind.Limiter){Change(_value with{CeilingDb=(float)Math.Clamp(-60*y,-24,0)});}
        else {Change(_value with{ThresholdDb=(float)(-60+x*60)});}
    }
    private double MaxHz=>Math.Min(20000,(_activeSampleRate??48000)*0.49);
    private void Draw()
    {
        var width=_plot.ActualWidth;
        if(width<=56){return;}
        _plot.Children.Clear();
        var dark=ActualTheme!=ElementTheme.Light;
        var contrastInk=Application.Current.Resources["ProgressBarForeground"] as SolidColorBrush;
        var ink=new SolidColorBrush(_highContrast && contrastInk is {} contrast?contrast.Color:dark?Microsoft.UI.Colors.White:Microsoft.UI.Colors.Black);
        var accent=_highContrast?ink:new SolidColorBrush(dark?Windows.UI.Color.FromArgb(255,166,255,0):Windows.UI.Color.FromArgb(255,63,99,0));
        var grid=new SolidColorBrush(dark?Windows.UI.Color.FromArgb(32,255,255,255):Windows.UI.Color.FromArgb(32,0,0,0));
        const double left=PlotLeft,top=PlotTop;
        var height=Math.Max(40,_plot.ActualHeight-PlotTop-PlotBottom);
        var plotWidth=width-left-PlotRight;
        bool frequency=Filter||_value.Kind==EffectKind.Gain;
        var minDb=frequency?(_value.Kind==EffectKind.Gain?-60:-24):-60;
        var maxDb=frequency?24:0;
        if(IsEq){minDb=-(int)EqLimits.MaxGainDb;maxDb=(int)EqLimits.MaxGainDb;}
        double Y(double db)=>top+(maxDb-Math.Clamp(db,minDb,maxDb))/(maxDb-minDb)*height;
        double X(double value)=>left+value*plotWidth;
        void Line(double x1,double y1,double x2,double y2,Brush brush,double thickness=1)
        {_plot.Children.Add(new Line {X1=x1,Y1=y1,X2=x2,Y2=y2,Stroke=brush,StrokeThickness=thickness,IsHitTestVisible=false});}
        void Label(string value,double x,double y)
        {var text=new TextBlock {Text=value,Style=TextStyles.Get(TextStyles.TertiaryCaption),IsHitTestVisible=false};Canvas.SetLeft(text,x);Canvas.SetTop(text,y);_plot.Children.Add(text);}
        // An x-axis label centred on its gridline, kept inside the plot.
        void AxisLabel(string value,double x,double y)
        {
            var text=new TextBlock {Text=value,Style=TextStyles.Get(TextStyles.TertiaryCaption),IsHitTestVisible=false};
            text.Measure(new Windows.Foundation.Size(double.PositiveInfinity,double.PositiveInfinity));
            var w=text.DesiredSize.Width;
            Canvas.SetLeft(text,Math.Clamp(x-w/2,0,Math.Max(0,width-w)));Canvas.SetTop(text,y);_plot.Children.Add(text);
        }
        var gridDb=IsEq?new[]{minDb,minDb/2,0,maxDb/2,maxDb}:frequency?new[]{minDb,0,24}:new[]{-60,-40,-20,0};
        foreach(var db in gridDb)
        {Line(left,Y(db),width-PlotRight,Y(db),grid);Label(IsEq&&db>0?$"+{db}":db.ToString(),0,Y(db)-8);}
        if(frequency)
        {
            foreach(var hz in new[]{20,100,1000,10000})
            {if(hz>MaxHz){continue;}var x=X(EffectResponse.ToSlider(hz,20,MaxHz,true));Line(x,top,x,top+height,grid);AxisLabel(hz>=1000?$"{hz/1000}k":hz.ToString(),x,top+height+6);}
            _plotTitle.Text=$"Frequency response · {(_activeSampleRate is null?"preview ":"")}{(_activeSampleRate??48000)/1000:0.#} kHz";
            _description.Text=IsEq
                ?$"Double-click the graph to add a band (up to {EqLimits.MaxBands}). Drag a band to set frequency and gain, scroll over it to set Q, right-click it for shape, bypass and delete."
                :Filter?"Drag the curve to set frequency.":"Drag the line to set gain.";
        }
        else
        {
            for(var db=-60;db<=0;db+=20){var x=X((db+60)/60.0);Line(x,top,x,top+height,grid);AxisLabel(db.ToString(),x,top+height+6);}
            Line(left,Y(-60),X(1),Y(0),grid);
            _plotTitle.Text="Transfer curve · input → output dBFS";
            _description.Text=_value.Kind==EffectKind.Gate?"Opening threshold shown. The gate closes 6 dB lower; attack and release smooth the change.":"Steady-state response. Attack and release control how quickly the live signal follows it.";
        }
        var rate=_activeSampleRate??48000;
        const int steps=240;
        if(IsEq && Band(_value) is {} selected && selected.Enabled)
        {
            // The selected band's own contribution, shaded under the total curve.
            var color=_highContrast?((SolidColorBrush)ink).Color:BandColors[_band%BandColors.Length];
            var area=new PointCollection {new(X(0),Y(0))};
            for(var i=0;i<=steps;i++)
            {var position=i/(double)steps;area.Add(new(X(position),Y(EffectResponse.BandDb(selected,EffectResponse.FromSlider(position,20,MaxHz,true),rate))));}
            area.Add(new(X(1),Y(0)));
            _plot.Children.Add(new Polygon {Points=area,Fill=new SolidColorBrush(Windows.UI.Color.FromArgb(48,color.R,color.G,color.B)),
                Stroke=new SolidColorBrush(Windows.UI.Color.FromArgb(140,color.R,color.G,color.B)),StrokeThickness=1,IsHitTestVisible=false});
        }
        var points=new PointCollection();
        for(var i=0;i<=steps;i++)
        {
            var position=i/(double)steps;
            var db=frequency?EffectResponse.FrequencyDb(_value,EffectResponse.FromSlider(position,20,MaxHz,true),rate):EffectResponse.SteadyOutputDb(_value,-60+60*position);
            points.Add(new(X(position),Y(db)));
        }
        _plot.Children.Add(new Polyline {Points=points,Stroke=accent,StrokeThickness=2,Opacity=_value.Enabled?1:0.45,IsHitTestVisible=false});
        if(IsEq){DrawNodes(ink);}
        AutomationProperties.SetName(_plot,$"{_label} {(_value.Enabled?"response":"bypassed response")}");
    }

    private void DrawNodes(SolidColorBrush ink)
    {
        var bands=Bands(_value);
        for(var i=0;i<bands.Count;i++)
        {
            var band=bands[i];
            var color=_highContrast?ink.Color:BandColors[i%BandColors.Length];
            var x=NodeX(band);var y=NodeY(band);
            var selected=i==_band;
            var node=new Ellipse
            {
                Width=NodeRadius*2,Height=NodeRadius*2,IsHitTestVisible=false,
                Fill=new SolidColorBrush(band.Enabled?color:Windows.UI.Color.FromArgb(70,color.R,color.G,color.B)),
                Stroke=selected?ink:new SolidColorBrush(Windows.UI.Color.FromArgb(160,0,0,0)),
                StrokeThickness=selected?2.5:1,
                Opacity=_value.Enabled?1:0.5,
            };
            Canvas.SetLeft(node,x-NodeRadius);Canvas.SetTop(node,y-NodeRadius);
            _plot.Children.Add(node);
            var number=new TextBlock
            {
                Text=(i+1).ToString(),FontSize=11,FontWeight=Microsoft.UI.Text.FontWeights.SemiBold,IsHitTestVisible=false,
                Foreground=new SolidColorBrush(band.Enabled&&!_highContrast?Microsoft.UI.Colors.Black:ink.Color),
                Width=NodeRadius*2,TextAlignment=TextAlignment.Center,
            };
            Canvas.SetLeft(number,x-NodeRadius);Canvas.SetTop(number,y-NodeRadius+0.5);
            _plot.Children.Add(number);
        }
        if(Band(_value) is {} current)
        {
            // Readout next to the selected node, kept inside the plot.
            var text=new TextBlock
            {
                Text=$"{(current.FrequencyHz>=1000?$"{current.FrequencyHz/1000:0.##} kHz":$"{current.FrequencyHz:0} Hz")}"
                    +(current.HasGain?$" · {current.GainDb:+0.0;-0.0;0} dB":"")+$" · Q {current.Q:0.##}",
                Style=TextStyles.Get(TextStyles.TertiaryCaption),IsHitTestVisible=false,
            };
            var x=Math.Clamp(NodeX(current)+NodeRadius+4,PlotLeft,Math.Max(PlotLeft,_plot.ActualWidth-PlotRight-170));
            var y=Math.Clamp(NodeY(current)-24,PlotTop,Math.Max(PlotTop,_plot.ActualHeight-PlotBottom-16));
            Canvas.SetLeft(text,x);Canvas.SetTop(text,y);
            _plot.Children.Add(text);
        }
    }
}
