## Install and update

yap runs on Windows 11 x64. Windows 11 on Arm uses the same installer under emulation.

1. Open [GitHub Releases](https://github.com/wiredincorp/yap/releases) and download the installer ending in `x64-unsigned.exe`. You can compare its SHA-256 with `SHA256SUMS.txt` on the same release.
2. Run it. It installs for your account, with no admin prompt. Windows may show a warning because the installer is not signed yet.
3. If setup says the [Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist) is missing, install that too. Most PCs already have it.

yap looks for updates by itself. When one is ready, a blue button takes the place of the logo at the top left. Click it to update. You can also check in **Settings › About**. Your settings, presets and sounds stay.

## Set up your mic

![Your mic goes into yap, and yap sends it through the virtual mic to Discord and OBS.](/guide/setup.svg)

The first time you open yap, a short guide walks you through these steps. Open it again from **Settings › About**.

1. Click the mic button at the bottom left. Pick your microphone. When you plug in a new one later, yap asks whether to switch to it.
2. In the same place, pick your virtual mic. This is the virtual cable that carries your voice to other apps. If you have none, choose **Get VB-CABLE** there: yap downloads it, opens its setup and picks it for you. If you have one, the **+** beside **Virtual mic** gets another. VB-CABLE is a donationware by VB-Audio, [www.vb-cable.com](https://www.vb-cable.com/).
3. Press **Start** at the bottom right and speak. The **In** and **Out** bars should move.

To hear yourself, turn on the headphones button beside the meters. Wear headphones, or your speakers will feed back into the mic.

To hear how you sound to others, press `Ctrl+K` and choose **Sound check**. It records ten seconds and plays them back.

## Effects and presets

Press `Ctrl+1` for **Mic**. Open **Presets** and pick a starting point such as **Clean voice**, **Podcast** or **Game chat**.

- **Let yap suggest them:** choose **Tune my voice**, record 12 seconds or choose a file, and say how you want to sound. Switch between **Now** and **Tuned**, then apply it. One press brings your old effects back.
- **Add:** choose **Add effect** for a built-in effect or a VST2 or VST3 plugin.
- **Reorder:** drag an effect up or down.
- **Remove:** pull it sideways.
- **Set the amount:** point at the effect's icon and scroll. With `Ctrl` held, scrolling works anywhere on the effect.
- **Edit:** click it. In the EQ, drag the dots, and use **Band** to add up to sixteen. More on that below.
- **Change your pitch:** add **Pitch** and turn the knob, or pick an octave up or down. It adds about 10 ms of delay.
- **Stay on the notes:** add **Tune**, pick **Natural**, **Tight** or **Robot**, and choose the key. Click a note to leave it out.

### The EQ

![Drag a dot to change a band, double-click to add one, and scroll over a dot for its width.](/guide/eq.svg)

The gray area is the sound before the EQ and the green line is the sound after it. Its levels are on the right, the curve's are on the left.

- **Add a band:** double-click, or drag the curve or a peak of the spectrum.
- **Change it:** drag its dot. While you drag, hold `Shift` for fine steps, `Alt` to keep to one direction, or `Ctrl` for the width.
- **Width or slope:** scroll over a dot. With `Ctrl` it changes the gain, with `Alt` how far a dynamic band moves.
- **Several at once:** drag a rectangle around the dots, or `Ctrl`-click them.
- **Only when it's loud:** turn **Dynamic**, then set the level where it starts with **Threshold**.
- **Left, right, mid or side:** in Headphones and the Mixer, a band can work on one part of the sound.

`Alt`-click a dot to turn it off, and right-click it for its shape and more. **Spectrum** sets how the analyzer looks.

Choose **Save** beside the preset name to keep your changes. The preset menu can also rename, duplicate, import and export your presets.

To sort your plugins, open **Settings › Plugins**. Star your favorites, and switch off the ones you never use.

## Discord and OBS

1. In Discord, open **Voice & Video** and set **Input Device** to your virtual cable. With VB-CABLE that is **CABLE Output**.
2. In OBS, add an **Audio Input Capture** source and pick the same device.
3. Speak, and check the meter in that app. Turn off its own noise suppression if your voice sounds hollow.

## Soundboard

![A soundboard with colored pads. Applause is playing.](/guide/soundboard.svg)

Press `Ctrl+4` and choose **Add sounds**. You can also drop in audio files, or a video to take the sound from it. Click a sound to play it and **Stop all** to silence everything.

Use the **…** on a sound to trim it, set its volume, or give it a color or picture. Drag sounds to reorder them. Right-click a sound and choose **Set a hotkey** to play it from any app. Choose **Small**, **Medium**, **Large** or **List** at the top right.

## App audio

![Mic, music and game, each with one slider for others and one for you.](/guide/mixer.svg)

1. Start the music or game you want to share and press `Ctrl+3` for **Mixer**. Apps that play sound show up by themselves, at zero, so nobody else hears them yet.
2. Raise the **Others** slider for what your call or stream hears, or choose **Share**. **You** is for your own headphones. Leave your call app at zero, or people will hear themselves.
3. If you already hear the app through Windows, keep **You** at zero so you don't hear it twice.

Every app has its own strip. Once you share it, it also has its own mute and effects. Hold a strip and drag it to change the order.

- **Stop sharing an app:** open the **…** on its strip. It stays in the mixer at zero.
- **Keep an app out of the mixer:** choose **Hide from the mixer** in the same menu. **+ Add** under the master levels brings it back.
- **Quiet apps:** an app's strip goes when it stops playing. Choose **Show quiet apps** under **+ Add** to see them all.
- **Hide an app from your speakers:** open the **…** on its strip. Others still hear it. This needs an output you don't listen to, such as a spare virtual cable.
- **Extra mix:** adds another mix for a recorder or a second app, with its own levels and output.
- **Key:** the footer names the key of the music that is playing. Click it to choose what it listens to.

## Headphones

![Headphones beside the five sliders of Quick.](/guide/headphones.svg)

Press `Ctrl+2` and click the curve beside your headphones at the bottom to tune everything you hear. This needs a second virtual cable, one your mic doesn't use. yap picks the route and says at the bottom if something needs fixing. Your headphones and their volume are there too, and clicking your headphones opens the device wheels.

**Quick** gives you five sliders. **Advanced** opens the full EQ.

To correct your headphones, open the dropdown at the top right and type what they are called. The presets come from [AutoEq](https://github.com/jaakkopasanen/AutoEq); you can also paste one or choose a file. The ones you used stay in the dropdown. Scroll over it to switch between them.

## Hotkeys

![A key mutes the mic, and a side mouse button plays a sound.](/guide/hotkeys.svg)

Set these in **Settings › Hotkeys**. Choose **Add**, then press the keys or a side mouse button. They work from any app, also while the yap window is closed.

- **Voice:** mute, push to talk, hear yourself, mic effects and headphone effects.
- **Soundboard:** stop all sounds, and one for each sound.

Inside yap, `Ctrl+1` to `Ctrl+4` switch tabs, `Ctrl+K` searches everything, `Ctrl+,`, the gear or a click on the yap logo opens Settings, and `Esc` goes back. `Ctrl +` and `Ctrl -` change the size of everything, up to 150%.

In a small window the tabs become a menu at the top left. To fit more on screen at any size, set **Settings › Appearance › Lists** to **Compact**.

## Troubleshooting

- **No sound in Discord or OBS?** Check that yap is started and not muted. Make sure the app uses the cable you picked in yap.
- **Crackling?** Open **Settings › Audio** and pick a safer buffer. It adds a little delay.
- **Plugin stopped?** Choose **Try again** on it. The other effects keep playing.
- **Sound keeps going after you close the window?** That is on purpose. Right-click the yap icon near the clock and choose **Stop audio and exit**.

For a [bug report](https://github.com/wiredincorp/yap/issues), say what you clicked and add the details from **Settings › About**.

## Developer reference

- [Architecture and audio engine](https://github.com/wiredincorp/yap/blob/main/docs/ARCHITECTURE.md)
- [Effects, presets and control protocol](https://github.com/wiredincorp/yap/blob/main/docs/M2.md)
- [Noise suppression](https://github.com/wiredincorp/yap/blob/main/docs/NOISE-SUPPRESSION.md)
- [VST3 hosting](https://github.com/wiredincorp/yap/blob/main/docs/VST3-HOSTING.md)
- [Build, installer and updates](https://github.com/wiredincorp/yap/blob/main/docs/DISTRIBUTION.md)
- [Clean Windows VM checklist](https://github.com/wiredincorp/yap/blob/main/docs/CLEAN-VM-CHECK.md)
- [Changelog](https://github.com/wiredincorp/yap/blob/main/CHANGELOG.md)
