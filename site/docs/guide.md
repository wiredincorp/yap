## Install and update

yap runs on Windows 11 x64. Windows 11 on Arm uses the same x64 installer under emulation.

1. Install the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) and the [Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).
2. Open [GitHub Releases](https://github.com/wiredincorp/yap/releases) and download the installer ending in `x64-unsigned.exe`. You can compare its SHA-256 with `SHA256SUMS.txt` on the same release.
3. Run the installer. It installs for your account without admin access. Windows may show a warning because the installer is unsigned.

To update, open **Settings › About › Check now**. Choose the pre-release channel for alpha builds. You can also run a newer installer over your current version. Both methods keep your settings and presets.

## Effects and presets

1. Pick your physical mic in the setup guide. Start the check and speak normally for five seconds. Aim for the shaded part of the input meter.
2. Try **Clean voice** and choose **Record and listen** to hear your processed voice.
3. Press `Ctrl+1` for **Mic**. Use **+** to add an effect or a VST2 or VST3 plugin. Drag effects to change their order.

Double-click the EQ graph to add a band, then drag it to adjust the sound. You can add up to eight bands. Press `Ctrl+S` to save your preset or `Ctrl+Shift+S` to save a new one.

## Discord and OBS

1. Choose **Connect to other apps** in the setup guide. Use an existing virtual cable or follow the setup steps for Steam or [VB-CABLE](https://vb-audio.com/Cable/).
2. Choose **Check virtual microphone** and speak. Note the recording device the guide names.
3. Select that device in Discord under **Input Device** or in OBS as an **Audio Input Capture** source. Start yap, unmute, and check the meter in the receiving app.

## Soundboard

Press `Ctrl+2` and choose **Add sounds**. You can also drop in an audio file or import the sound from a video. Use a pad’s menu to trim the clip, change its volume or add an image. Drag pads to reorder them.

Click a pad or use `1` through `9` for the first nine pads. Choose **Stop all** to silence them. For shortcuts that work while another app has focus, open **Settings › Hotkeys**.

## App audio

1. Start the music or game you want to share. Press `Ctrl+3` in yap and select the app. Leave your call app off to avoid sending voices back into the call.
2. Press `Ctrl+5` for **Mixer**. Adjust **OUT** for the people in your call or stream. Use **MON** for your own headphones.
3. If Windows already plays the app through your headphones, keep its monitor level at zero to avoid hearing it twice. Check the mix in Discord or OBS.

## Headphones

Press `Ctrl+4` and choose **Set up headphone EQ**. Select a spare virtual cable and your headphones. Turn on **Play all Windows sound through it** to process music, games and calls.

The headphone effects have their own settings. Press `Ctrl+1` to return to the mic chain. Use headphones when monitoring your mic to prevent feedback.

## Troubleshooting

- **No sound in Discord or OBS?** Check that yap is running and unmuted. Match the app’s input to the recording device in the setup guide.
- **Too quiet or distorted?** Check the input and output meters and run **Sound check** in **Settings › Audio**.
- **Plugin stopped?** Choose **Retry** on its card.
- **Audio kept playing after you closed the window?** Right-click the tray icon and choose **Stop audio and exit**.

For a [bug report](https://github.com/wiredincorp/yap/issues), include what you clicked and the result of **Settings › About › Copy diagnostics**.

## Developer reference

- [Architecture and audio engine](https://github.com/wiredincorp/yap/blob/main/docs/ARCHITECTURE.md)
- [Effects, presets and control protocol](https://github.com/wiredincorp/yap/blob/main/docs/M2.md)
- [Noise suppression](https://github.com/wiredincorp/yap/blob/main/docs/NOISE-SUPPRESSION.md)
- [VST3 hosting](https://github.com/wiredincorp/yap/blob/main/docs/VST3-HOSTING.md)
- [Build, installer and updates](https://github.com/wiredincorp/yap/blob/main/docs/DISTRIBUTION.md)
- [Clean Windows VM checklist](https://github.com/wiredincorp/yap/blob/main/docs/CLEAN-VM-CHECK.md)
- [Changelog](https://github.com/wiredincorp/yap/blob/main/CHANGELOG.md)
