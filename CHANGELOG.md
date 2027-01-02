# Changelog

## Unreleased

- **Choose your devices on wheels.** Click your microphone or headphones at the bottom. The window
  makes room for three wheels: your mic, your headphones and the virtual mic. Roll, flick or click
  one, and yap switches once it rests.
- **Set up your headphones there too.** Turn on effects for what you hear under the headphones. If
  they need a virtual cable, yap gets it and turns the effects on when it is installed.
- **Presets for your headphones, right in yap.** On the Headphones page, open the dropdown and type
  what your headphones are called. yap gets the preset from
  [AutoEq](https://github.com/jaakkopasanen/AutoEq), which has more than 6,000 models, and applies
  it. Your presets stay in the dropdown: scroll over it to switch between them without opening it.
- **The footer follows the page.** On the Headphones page, your headphones and their volume take
  the place of the microphone and its levels, so the page itself is all EQ and effects.
- **Quieter buttons.** Mute, Hear yourself and the headphone effects switch in the footer are now
  icons that change colour.
- **Turn off animations** under **Settings › Appearance**. Until you change it, yap does as Windows
  does.
- **A calmer EQ.** The dots behind the curves are gone, and the headphones' EQ has headphones as
  its icon.
- **Echo warnings show once.** Warnings about your sound now appear only in the popup at the corner
  of the screen, never in yap at the same time.
- **Add AI apps whenever you like.** If you didn't tick it in setup, **Settings › Appearance › Use
  yap in another app** now adds what AI apps need. yap restarts once, and updates keep it.
- **One web address for ChatGPT, Claude and Muse**: `https://mcp.yap.rip/mcp`. Turn it on in yap and
  type the code it shows. You no longer have to run an address of your own. It works while yap is
  open, and one button turns it off.
- **The logo opens the page menu**, and **Tune my voice** moved into **Add effect**.
- **yap works with the GoXLR and GoXLR Mini.** It knows which of their devices is your mic.
  - yap no longer offers Broadcast Stream Mix, VOD or Sample as a new mic. If yap listens to one of
    them, it says so and switches to Chat Mic with one click.
  - Calls stay on the Chat fader when you turn on headphone effects, and when yap fixes where
    Discord or Windows plays.
  - Music you already hear on another fader no longer plays twice when you hear yourself.
  - Apps you hide from your speakers no longer go to another GoXLR fader, where you still heard them.
  - With the GoXLR's ASIO driver, yap records your mic and not the stream mix.
  - Setup says what to change in the GoXLR app, so your stream doesn't get your mic without yap.
- **Apps you hide from your speakers go back where they were.** If you chose an output for one in
  Windows, it returns to that output and not to the Windows default.

## 1.10a

- **Tune my voice.** On the Mic page, record 12 seconds or choose a file and say how it should sound.
  yap measures it on your PC and suggests effects. Switch between **Now** and **Tuned** while it
  plays, then apply it or leave it. Your effects from before are saved as a preset, and one press
  brings them back. The recording is deleted when you close the page.
- **Use yap in Claude Code, Codex, Cursor and other AI apps on your PC.** They can look at your
  setup, suggest effects and change them when you say yes. Tick **Let AI apps help with your
  sound** in setup, then connect one under **Settings › Appearance › Use yap in another app**. It
  is off unless you choose it. Claude, ChatGPT and Muse on the web also need a public address that
  you run yourself. That part is new and has not been tried with real accounts yet.
- **Old presets are safe too.** yap now checks a preset's plugins each time you pick it, in the app
  or from the tray, so a preset you imported before 1.9.1 can't run someone else's file either. It
  runs without a plugin you don't have, says which, and uses it again once a scan finds it.
- **VB-CABLE's setup is guarded.** yap checks every file of it and keeps them locked until you
  close the setup, so no other program can swap one before it runs as administrator.
- **Settings lines up in a small window.** The page's name now stands right beside Back, in the
  same place as on every other page.

## 1.9.1

yap's first stable release. Tune is here: live pitch correction, built in and open. With it come
vocal effects, a page of its own for every effect, and a faster way to hear yourself.

### Stable

- **Off the test channel.** Copies on either update channel get this version. Unless you chose
  **Pre-release** in **Settings › About**, yap now offers you finished versions only.
- **Shared presets can only use your own plugins.** An imported preset could name any file on your
  PC or a network, and picking the preset ran it. yap now takes a plugin only from your plugin
  list, finds it even when it is installed somewhere else, and says what it left out. If you
  imported presets from people you don't know, delete them and import them again.

### Tune

- **Tune keeps your voice on the right notes, live.** Pick **Natural**, **Tight** or **Robot**,
  choose the key or let yap take it from the music, and sing. **Speed** sets how fast it pulls,
  **Amount** how far.
- **See what you sing.** Your notes and what others hear scroll past together. In a small window
  they become a ring. Click a note to leave it out, or right-click to let it through untouched.
- **As late as it has to be.** Tune waits for about half a wave of your voice while it corrects:
  5 ms for a low voice, 2 to 3 for a higher one, and next to nothing the rest of the time.
- **Built in, and open.** Tune comes with yap like every other effect, under **Vocal effects** in
  **Add effect**, and its code is in yap's repository. The setup guide now asks what you use yap
  for and hides the rest.
- **Separate versions for you and your listeners.** Turn it on and you hear the quick Tune, so
  singing feels right, while others get a smoother one 20 ms later. It starts notes on pitch and
  leaves speech alone. Plugins after Tune are then heard by others only.

### Every effect has its own page

- **See what it does, and drag it.** The other effects now have a display like the EQ's. Pull a
  reverb's walls back, move an echo to its note, stand your doubles further apart, or drag a
  gate's line to where your voice starts. Your voice lights the picture as you talk, and what an
  effect takes away stays behind in grey.
- **Large numbers you can turn.** Drag or scroll them, click to type, or double-click the picture
  to reset. Shift makes any drag finer.
- **Add effect starts with the EQ**, and the vocal effects come after the rest.
- **Searching gets the whole window** when it is small, in **Add effect** and in the search at the
  top. Both have an X to close them.
- **Close the categories you don't need** in **Add effect** by clicking their names. They stay
  closed next time, and searching still finds what is in them.
- The page's name sits closer to the logo in a small window.

### Hear yourself without the wait

- **Straight through your interface.** With an ASIO interface, yap can play your voice to its
  headphones through the interface's own driver, not Windows. On an EVO 8 that took 5 ms, where
  Windows took 39. Turn it on in **Settings › Output**, or on the Tune page when yap sees that
  you'd notice. Effects on what you hear don't apply to your voice there.
- **An honest "Hearing yourself".** The figure under the delay now counts the effects you hear
  and the headphone path too.

### Vocal effects

- **Reverb.** Plate, hall or room, from a short space to a twelve-second one. It can wait before
  it starts, leave out the lows, and step back while you talk.
- **Delay.** A slap, repeating echoes, or ping-pong from side to side. Set a time, or a tempo with
  **Tap tempo** and a note length. **Throws only** echoes just the words you hold the button
  for.
- **Doubler.** Two more takes of you, slightly out of tune, to either side. It holds up when
  someone listens in mono.
- **Saturation.** Tube, console and tape warmth, or **Air** for sparkle on the highs. Driving it
  harder doesn't make you louder.
- **Compressor characters.** **Smooth**, **Punchy** and **Glue** beside the clean one you know.
- **Your voice stays on time.** None of these holds your voice back: reverb, echoes and doubles
  are added next to it. Two in a row can each hear just your voice instead of each other.
- **Six vocal chains** in **Presets**: Confession, Lucid, Sugar Rush, Halo, Heartbreak and Orbit.
  They are about as loud as the other presets.
- Don't need them? Turn off **Vocal effects** in Settings, Appearance.

### Soundboard tracks

- **Trimming keeps the track.** The trim editor's play button hears the part that plays, and
  starts audio first if it was stopped. With **Keep the full track** on (in the editor and in
  Settings), a trimmed sound keeps the whole download: trim it again any time, or **Make
  another sound** to cut a different part of the same track into its own pad. Turn it off if
  you would rather keep only the part that plays; the scissors then do that, for good.

### Favorite effects

- **Keep the effects you use on top.** Point at anything in **Add effect** and click its star.
  Favorites stand first in the list, for the effects that come with yap as well as plugins.
  With the keyboard, go to a row, press the right arrow and then Enter.

### Presets that agree on volume

- **Switching presets no longer jumps.** Clean voice, Broadcast, Podcast, Noisy room, Game
  chat and the new **Meeting** starter all land at the same level, so you can change your
  mind mid-sentence. **Singing** joins them too, gentler, so your dynamics stay yours.
  Chains you saved are untouched.
- **Clearer, less harsh.** Presence and softer S sounds now sit after the compressor, gates
  ease down instead of chopping word tails, and Game chat stops cutting the bottom out of
  your voice. The compressor styles are gentler as well; Squash and Peaks stay for play.

## 1.9.0-a

Each app is heard once, the mixer is calmer, and yap takes less memory and does less work
in the background. yap is still an alpha.

### Nothing twice

- **Apps are heard once.** An app you raise in the mixer went on playing on its own output, so
  on the same headphones you heard it twice, a tenth of a second apart. yap now knows where each
  app plays and leaves its own copy out there. The same goes for others when an app already plays
  into your virtual mic, and for two apps that carry the same sound. Your levels stay as you set
  them, and count again when the app plays somewhere else.
- **A warning for shared screens.** When you share your whole screen with sound while your mic
  carries an app too, yap says that people can hear it twice and takes it out with a click.

### A calmer mixer

- **One app, one strip.** An app and its helper programs, such as Discord and its media engine
  or Steam and its web view, are one strip with the app's name. If you had shared both, yap
  joins them and keeps the louder level.
- **Everything lines up.** Strips stand in the middle of the window with the same space around
  them, and no longer stretch to fill it. Each reads from top to bottom: what it is, how loud it
  is for others and for you, then mute and effects.
- **Only what matters stands out.** Strips are part of the window until you point at one. What
  is muted or not heard by anyone steps back. In a list, **Others hear** and **You hear** stand
  once over their columns.
- **Nothing out of sight.** On **Automatic**, the mixer turns into a list when its strips would
  not all fit.

### Only what you use

- **Turn pages off.** Headphones, Mixer and Soundboard each have a switch in
  **Settings › Appearance**, or right-click the tabs. They come back the way you left them.
- **Where the delay comes from.** Point at the delay in the footer to see each part of it.
- **A quieter footer.** The microphone is part of the bar until you point at it. The headphones
  can stand there too: right-click the footer and choose **Headphones**.
- **A simpler Headphones page.** The headphones, volume and switch stand on the page itself.

### Lighter in the background

- **Sounds give their memory back.** Every soundboard sound you played stayed in memory, twice,
  until yap closed. yap now keeps the latest ones only, up to 24 MB, and lets go of them three
  minutes after you last played them.
- **Less work while it waits.** yap finds out which apps run in a fraction of the time (on
  Windows 11 24H2 and later), and asks Windows for its devices only when they change.

## 1.8.6-a

yap's window uses much less of your processor. Nothing looks or works differently, and
yap is still an alpha.

### Lighter

- **Moving levels cost less.** On fast screens yap drew its whole window for every refresh,
  up to 240 times a second. Levels and spectra now move at a steady 50 to 95 frames a
  second. Dragging and sliding still use every frame of your screen.
- **Rest when nothing plays.** An open equalizer no longer keeps drawing while the sound
  is stopped.
- **Soundboards with pictures.** A full one kept a whole processor core busy while sound ran.
  It now takes about a quarter of that. The themes in **Settings › Appearance** are lighter too.

## 1.8.5-a

yap takes any colours you like, the soundboard gets sounds from links and pictures, and
the equalizer, mixer and footer are easier to read and arrange. yap is still an alpha.

### Themes

- **Change every colour.** **Settings › Appearance** has a set of ready-made themes, and
  each one can be edited layer by layer: window, panels, menus, text, accent, levels and more.
- **Themes from the store.** Search [Open VSX](https://open-vsx.org), which holds the themes
  made for VS Code, and install one with a click. Each one links to its source.
- **Your own themes.** Save as many as you like, and copy, rename, export and import them.

### Soundboard

- **Sounds from links.** **From a link** takes a sound from YouTube and the other sites
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) knows, with its picture. It is an add-on: yap
  gets it only when you ask, and can update or remove it. Only take sounds you have the right to use.
- **Pictures.** Give any sound a picture: right-click it, or drop a picture on it.
- **Better trimming.** Scroll to zoom into the wave, type an exact start and end, and use
  the scissors to keep only that part of the file.

### Equalizer

- **A new display.** The spectrum is drawn like the lights of a hardware meter, with a thin
  curve and numbered bands over it, and the chosen band's values in large type.
- **One key per band.** Bands, shapes and slopes have their own keys under the graph.

### Mixer

- **It uses the window it has.** Strips grow and shrink to fit, or stay small, medium or large.
- **Place it.** Put the strips to the left, middle or right, and the master levels on either
  side. The view button under the levels has all of it.

### Footer

- **The delay has its own place.** It is apart from the power button: move it or hide it.
- **Just drag.** Pull any part to the left, middle or right of the footer. A mark shows
  where it will land, and Esc puts it back.

### Right-click the logo

- **A short menu.** Check for updates, see what's new, open Settings, report a problem
  or quit yap.

### Credits

- **Links to the work of others.** Whatever yap gets from the web, or is built on, now links
  to where it comes from. **Settings › About** lists it.

## 1.8.0-a

yap rebuilds its equalizer with an accurate spectrum and dynamic bands, shows only
apps making sound in the mixer, lets you arrange the footer, and warns about call
echo. yap is still an alpha.

### Equalizer

- **The spectrum is right.** It shows the sound just before and just after this EQ, not
  the whole effect list, with levels in dB at the side and twice as many points. The
  curve is drawn from the same filters that run on your sound.
- **Set it up your way.** Click **Spectrum** for speed, detail, scale, tilt and freeze.
- **Grab a peak.** Drag a peak of the spectrum, or the curve itself, to make a band there.
- **Dynamic bands.** The new **Dynamic** knob lets a band move only when its part of the
  sound is loud. The graph shows how far it can go and where it is now.
- **Left, right, mid or side.** Each band in Headphones and the Mixer can work on one part
  of the stereo sound.
- **Several bands at once.** Drag a rectangle around them, or Ctrl-click, then change them
  together.
- **Mouse shortcuts.** Double-click adds a band, scroll changes its width or slope,
  Alt-click turns it off, and right-click has the rest. While you drag, hold Shift for
  fine steps, Ctrl for the width, or Alt to keep to one direction.
- **More room.** The range goes from 3 to 30 dB and grows when a band needs it. Cuts go up
  to 96 dB per octave. You can type a note such as A4 as a frequency.
- Older versions of yap can't open an EQ that uses left, right, mid, side or a cut steeper
  than 48 dB per octave.

### Mixer

- **Only apps you can hear have a strip.** yap listens for sound itself, so an app that
  keeps a silent stream open no longer shows. A strip goes 12 seconds after its app goes quiet.
- **+ Add**, under the master levels, holds the second input, extra mixes and every other
  app. **Show quiet apps** gives each open one a strip.
- **Shorter strips.** They wrap into rows instead of running off the side, and nothing is
  cut off at the bottom. The master levels keep their height.

### Footer

- **The key has moved here** from the Headphones and Mixer pages, so you see it everywhere.
  Click it to choose what it listens to, and to write it as A minor or 8A.
- **Three level styles.** Right-click the levels for bars, moving waves, or the blocks and
  peaks of an old music player.
- **Arrange it.** Right-click, choose **Move things around**, and drag the parts, or hide them.

### Echo warnings

- **yap says when people in a call may hear themselves**: a call that plays into your mic,
  Hear yourself or headphone effects while you share your screen, or a mic that records
  your PC. Most have a button that fixes it.
- It shows over other windows too, while yap is open. **Settings › Audio** turns it off.

## 1.7.0-a

yap cuts out and freezes less, sets up your virtual cable for you, and fits into
much smaller windows. yap is still an alpha.

### Fewer dropouts

- **Your mic only**: yap uses the mic you picked and no other. If it disconnects, yap says so, waits, and carries on when it returns.
- **No more second of silence**: starting or changing devices with a virtual cable no longer goes quiet while yap tests the cable each time.
- **Faster recovery**: after a hiccup, audio is tried again in a tenth of a second instead of two.
- **Resume plugins without a gap**: your mic keeps going while they load.
- **Fewer false alarms**: restarting, shutting down or losing power no longer pauses your plugins.
- **Settings survive**: one value yap can't read no longer resets all the others.

### New microphones

- **yap asks once**: plug in a new mic and yap offers to switch to it or keep the one you have. It never switches by itself.

### Fewer freezes

- **A stuck plugin stays its own problem**: if one stops responding, yap goes on without it and puts it back when it answers.
- **A stuck plugin window no longer freezes yap**.
- **Stuck devices don't hold yap up**: yap says which driver isn't responding, keeps trying and lets you pick another.
- **Mute works at once**, also while a plugin loads or a device opens.

### Virtual cables

- **Get one from the guide**: press VB-CABLE and yap downloads it, opens its setup, picks it when it's ready and tells you which mic to choose.
- **Set up for you**: yap turns the cable on, matches both sides and fixes its level. If something changes later, there's a **Fix** button.
- **Another one is a click away**: with a cable installed, the **+** beside **Virtual mic** shows more you can get.

### Mixer, effects and small windows

- **Apps show up in the mixer by themselves.** Every app that plays sound has a strip,
  at zero. Nobody else hears it until you raise its slider or choose **Share**.
- **Hide from the mixer**, in the menu of a strip, keeps an app out. **Hidden apps**
  brings it back. Parts of Windows start out hidden.
- **Pitch effect.** Makes a voice higher or lower, up to two octaves either way. It
  adds about 10 ms of delay. Older versions of yap can't open an effect list with it.
- **Works in much smaller windows**, down to 330 by 340. The tabs become one menu,
  and the mixer turns into a list.
- **Compact lists.** Effects, sounds, plugins, menus and mixer strips take less room in
  a small window. **Settings › Appearance › Lists** turns that on or off for good.
- **Tidier title bar.** Search and Settings are buttons at the right.
- **Sounds play when the mouse moves a little during a click.** If a sound can't play,
  yap now says why.
- The faded edges on lists are gone.

## 1.6.0-a

yap has a new app. It opens about twice as fast, looks simpler and keeps your
settings, presets and sounds. yap is still an alpha.

### Faster

- **Opens twice as fast**: the window is up in 0.25 seconds instead of 0.57 on the same PC.
- **Smaller install**: about 45 MB on disk instead of 223 MB.
- **One less thing to install**: yap no longer needs .NET.

### What moved

- **Tabs at the top**: Mic, Headphones, Mixer and Soundboard. `Ctrl+1` to `Ctrl+4` switch between them.
- **Mic and virtual mic**: one button at the bottom left picks both.
- **Presets**: at the top of the effect list, with starting points like Clean voice, Podcast and Game chat.
- **Interface size**: 100% to 150% in **Settings › Appearance**, or `Ctrl +` and `Ctrl -`.
- **Settings**: Appearance, Audio, Hotkeys, Plugins and About are tabs now. Click the yap logo or press `Ctrl+,`.

### Effects

- **Long lists scroll**: the mouse wheel moves the list when it doesn't fit.
- **Set the amount with the wheel**: point at an effect's icon and scroll. `Ctrl` and the wheel works anywhere on the effect.
- **Drag to reorder**: pull an effect sideways to remove it.
- **EQ**: up to 16 bands, with the note under each one, smoother curves and clean edges.
- **Your presets**: rename, duplicate, import and export them from the preset menu. Names can have capitals and spaces.

### Headphones

- **Quick or Advanced**: five simple sliders, or the full EQ.
- **AutoEq**: paste or open a tuning made for your headphones.
- **Less to set up**: yap picks the way your sound travels and tells you if something is off.

### Mixer

- **Others and You**: every sound has one slider for your call and one for your ears.
- **Every app has its own strip**: music and a game no longer share one slider. Each has its own levels, mute and effects.
- **Put them in your order**: hold a strip and drag it where you want it.
- **Extra mixes**: make another mix for a recorder or a second app, with its own levels.
- **Hide an app from your speakers**: others still hear it, you don't. It needs an output you don't listen to, such as a spare virtual cable.
- **Key**: names the key of what is playing, under the levels. It listens for a few seconds and stays put instead of jumping around.

### Soundboard

- **Full color**: pads and the list show each sound's color.
- **Hotkeys for single sounds**: right-click a sound and choose **Set a hotkey**.
- **More room**: up to 96 sounds, as small, medium or large pads or a list.

### Plugins

- **Side by side**: folders on the left, plugins on the right.
- **Favorites**: star the ones you like and switch off the ones you don't.

### Hotkeys

- **A clearer page**: every hotkey is shown as keys, and lights up when you use it. A sound can get its hotkey right there.
- **They keep working** when you close the window and yap sits in the tray.
- **Side mouse buttons** can be hotkeys too, such as for push to talk.
- **New ones**: turn your mic effects or your headphone effects on and off.

### Setup and sound check

- **Setup guide**: five short steps from picking your mic to being heard in Discord. Open it again from **Settings › About**.
- **Mic level**: talk for five seconds and yap says if your mic is too quiet, too loud or just right.
- **Sound check**: record ten seconds and hear how you sound to others.

### Why a new app

- **We dropped WinUI for GPUI**: the old window was built with Microsoft's WinUI. The new one uses GPUI, which draws straight on your graphics card. That is why it opens faster and takes less space.
- **Still an alpha**: yap works day to day, but expect rough edges and changes between builds.

## 1.5.0-a

This release redesigns the mixer into a compact dual-lane console with a
unified preset switcher, upgrades the soundboard with pad images, view sizes,
drag-to-reorder and video audio import, splits the effect browser and plugin
library by folder with parameter dropdowns, and refreshes the title bar,
footer, settings contrast and notifications. Installed copies of 1.0.0-alpha.2
or later update to it on their own (pre-release channel).

### Mixer and presets

- The **Mixer** page is now a compact console of horizontal strips (**MIC**,
  **IN2**, **SFX**, **APP**, **MIX**) with side-by-side **OUT** and **MON**
  meter/fader lanes, replacing the **Others hear / My monitor** switch so both
  mixes are visible at once. Each strip has **M** (mute), **FX** and **···**
  buttons, and a pinned **MASTER** meter with peak hold sits on the right.
- Clicking a strip opens its **Sources**, **Effects** and **Routing** tabs in a
  right-hand inspector (docking below on narrow windows), replacing the old App
  audio card and Advanced expander.
- One persistent preset chip on the Mic header and Mixer toolbar replaces the
  old preset overlay and raw JSON box. It shows an unsaved-changes dot, a
  plain-English diff with **Revert**, search, **Save** (`Ctrl+S`), **Save as
  new** (`Ctrl+Shift+S`), file-picker import/export, rename, duplicate and
  delete (`presets.manage.v1`).

### Soundboard

- **Pad images**: attach pictures (`png`, `jpg`, `gif`, `webp`, `bmp`) via a
  pad's menu or by dropping an image onto a pad, rendered with a legible scrim
  and playing progress bar.
- **Dynamic sizes and List view**: switch between **S**, **M**, **L** grid
  pads (scaling with window width) and a dense **List** view (`Ctrl+±` /
  `Ctrl+Wheel` also resize; remembered across restarts).
- **Click-hold-drag reorder**: press and hold or drag pads in grid or list
  view to reorder them without breaking click-to-play or file drops, with
  `Ctrl+Shift+Arrow` and menu moves for keyboard use.
- **Audio from video**: add or drop video files (`mp4`, `mov`, `mkv`, `webm`,
  `avi`, `wmv`) to extract their audio track via Windows Media Foundation with
  progress reporting and silent-video detection.

### Plugins and effects

- **Split-view library and browser**: **Add effect** and **Settings › Plugins**
  now show scanned folders on the left and effects/plugins on the right, with
  type/format, vendor and category filters and a bottom-right **Add folder**
  picker.
- **Parameter controls**: discrete plugin parameters with named choices render
  as dropdowns instead of stepping side-to-side, 2-state parameters render as
  toggles, rows group by plugin unit, and search filters names, units and
  choices.
- **Embedded editor popup hardening**: improved foreground and Win32 focus
  handoff when clicking inside embedded VST3/VST2 editors so native dropdown
  menus open more reliably across processes, and exposed UI Automation
  `RangeValue` on built-in parameter controls.

### Shell, footer, notifications and Settings

- Section tabs (**Mic**, **Headphones**, **Mixer**, **Soundboard**) are
  centred in the title bar, keeping narrow-window fallback and drag regions.
- The bottom bar is regrouped by target: **Mic** (device name over input
  channels, with both in its flyout), **Virtual mic** (target cable and on/off),
  and **Output** (monitor/output device over delay and sample rate).
- Transient messages now appear as bottom-right in-app notification cards, with
  an optional off-by-default **Settings › Appearance › Show Windows
  notifications** toggle for background alerts.
- Settings section headers use accent text and selected segments stand out
  clearly in Dark, Light and High Contrast themes; About links **wired-in** to
  `https://wiredin.dev` without brackets.

## 1.4.0-a

This release redesigns yap around four tabs, turns the mixer into a set of
faders and lets you choose an update channel. Installed copies of
1.0.0-alpha.2 or later update to it on their own.

### Layout

- **Mic**, **Headphones**, **Mixer** and **Soundboard** are one row of tabs
  in the title bar. They replace the sidebar and the section menu, which
  listed the same pages twice. In a narrow window the tabs move below the
  title bar. Ctrl+1 to Ctrl+5 still work, and each section remembers its
  last view while yap is open.
- **Mic overview** lets you try a starting sound or resume setup.
- The setup guide checks your mic, lets you try a preset and hear it played
  back, and then connects yap to Discord or other apps through a virtual
  cable. It ends with a summary that offers the next missing step.

### Mixer

- **Channels** and **App audio** are one **Mixer** page, with a fader for
  each source: your mic, the soundboard, shared apps and a second input.
- **Others hear** and **My monitor** keep separate levels. The fader line is
  green for others and blue for your monitor.
- To set an exact level, click the percentage and type 0 to 100, then press
  Enter (Esc cancels). **−** and **+** and the arrow keys move one percentage
  point at a time, or you can drag the wider grip.
- **Add source** chooses which apps to share and turns on a second input.
  App groups, extra mixes and speaker routing are under **Advanced**.

### Updates

- **Settings › About › Channel** chooses **Stable** or **Pre-release**.
  Stable installs finished releases only. Pre-release also installs test
  versions, which get features first. Until you choose, a pre-release copy
  (such as this one) follows pre-releases and a stable copy stays on
  stable. yap never installs an older version, so a pre-release copy
  switched to Stable waits for a newer stable release. Switching channel
  checks again straight away and drops an update already downloaded from
  the other channel.

### Fixes

- A fader could jump back to an old value right after you changed it on a
  busy PC.
- In light mode, or when yap's theme differs from Windows, the fader line
  and the minimize, maximize and close buttons were nearly invisible.

## 1.3.0-a

This release adds a High quality mode to noise suppression. It is off until you
choose it. Installed copies of 1.0.0-alpha.2 or later update to it on their own.

### Noise suppression

- Noise suppression has a third **Mode**, **High quality · +55 ms**, which
  runs DeepFilterNet3 instead of RNNoise. It removes more of the noise under
  your voice (hiss most of all), but uses more CPU (about 2.5% of one core
  instead of 1%) and delays your voice by 55 ms, your monitor too unless
  **Monitor hears** skips slow effects. The model is built into yap: nothing
  to download. While it loads, or if your PC falls behind, More removal plays
  in its place, so the sound never drops out. No delay stays the default;
  try High quality by ear if the other modes leave too much noise.

## 1.2.0-a

This release adds noise suppression, with a voice-aware gate and an optional
inline mode, and mixer channels (app groups, the soundboard and a second
input, each with its own level and effects). What you hear and what the stream
hears are separate mixes, and you can add up to four mixes of your own, each
on its own virtual cable. Apps you send into your mic can be taken off your
speakers. Global hotkeys mute, push to talk, switch the monitor and play
soundboard pads from any app. On the latency side, the footer lists where the
delay comes from, plugins show the delay they add, a fast monitor skips slow
effects in your headphones, and yap can set the ASIO buffer size. There is
also a sound check that plays your processed voice back to you, an amount for
every effect, a lock for the Windows mic level, a mic level check, a hint for
sample rate mismatches, one footer button for the output, and yap spots audio
devices whose driver is stuck. Installed copies of 1.0.0-alpha.2 or later,
including 1.1.0-a, update to it on their own.

### Effect amount

- Every effect now has an **amount**: how much of it you hear, from 0% (your
  voice untouched) to 100%. Below 100% yap blends your untouched voice back in,
  like a mix knob on a mixer slot. Plugins work too: yap delays the
  untouched share by the plugin's own delay, so the two line up instead of
  sounding hollow.
- Scroll over an effect in the sidebar to change its amount in 5% steps, or
  hold Shift for 1% steps. It doesn't select the effect. With an effect
  selected, + and − do the same. The row shows the amount while you change
  it, and a thin bar under it stays while the amount is below 100%. Ctrl and
  the wheel scroll the list. **Full amount** in the row's menu puts it back to 100%.
- The compressor's **Mix** knob is the same setting, and editors' curves show
  the blended sound.

### Sound check

- New **Sound check**: yap records 10 seconds of your mic with its effects,
  then plays it back so you hear yourself as others do. Use it to hear what a
  preset or noise suppression does. It plays on your monitor output, or on
  your default speakers or headphones while monitoring is off, and never into
  the virtual cable. Afterwards it says if your voice was very quiet or
  reached full scale. Find it in the setup guide's microphone step, in
  **Settings › Audio**, and as **Sound check** in Ctrl+K.

### Channels

- New **Channels** page (Ctrl+5): the soundboard, app audio and a second
  input are channels, each with a level (0–200 %), a mute, a meter and its
  own chain of built-in effects. The mic and "what you hear" are linked at
  the top and bottom of the page.
- **App groups**: add up to four groups next to the default **App audio**
  group, rename or remove them, and choose an app's group on the **App
  audio** page. Removing a group moves its apps back to **App audio**.
- **Second input**: mix in another mic or instrument through Windows shared
  mode. It is off by default. Its buffer is **Steady · 40 ms** by default;
  **Balanced · 25 ms** and **Quick · 15 ms** add less delay but can click
  when the two devices drift. Noise suppression works on its chain.
- The soundboard channel's level is the soundboard volume, so existing
  settings keep their level. Channels are saved in `channels.json`; without
  it every channel is at 100 % with no effects.
- The **Headphones** page is now **What you hear**, and headphone EQ is
  described as "effects on what you hear".
- Design: [docs/adr/0001-mixer-channels.md](docs/adr/0001-mixer-channels.md).

### Monitor and stream mixes

- **What you hear and what the stream hears** are now two mixes. On
  **Channels**, the mic and every channel (each app group, the soundboard and
  the second input) have a **Stream** level and a **You hear** level, after
  the channel's own level. Send music to the stream without it echoing in
  your headphones, preview a sound in your headphones only, or take your own
  voice out of your monitor. Levels move smoothly, without clicks.
- Nothing changes until you move a slider: the stream hears everything, and
  your monitor hears your mic, the soundboard and the second input but not
  app audio. Saved channels load with that routing.
- Turning an app group up in **You hear** plays those apps twice (from the
  app and, a little later, from yap); its tooltip says so.

### Your own mixes

- **Add mix** on **Channels** makes up to four mixes besides the stream and
  what you hear, such as a chat without the music and a recording with
  everything. The mic and every channel get a level in each mix. A new mix
  has your voice alone and plays nowhere until you pick an output.
- Each mix plays on up to four outputs, usually a virtual cable that a
  recorder or chat app uses as its mic; its card names the recording device to
  pick there and shows the delay. Each mix needs a cable of its own: Windows
  adds together what plays to one device, so you can't pick a cable that
  already carries the stream, your monitor or another mix.
- **Mute** and push to talk silence every mix as well as the stream, so no app
  hears you while yap is muted. Each mix also has its own mute. Mixes play
  while yap's audio runs.

### App audio

- **Take apps off your speakers**: an app you send into your mic used to keep
  playing on your speakers too. Turn on **Take apps off your speakers** in
  **App audio** (Ctrl+3), choose an output you don't listen to (a spare
  virtual cable, say), and press the speaker button on an app. While that app
  is in your mic, yap sends it to that output, so it reaches your listeners
  through its channel only. It goes back to your speakers when its capture
  stops, when you turn the setting or the button off, and when yap exits;
  after a crash, the next time the app runs. Off until you turn it on.
- It uses Windows' per-app output setting, which has no documented API (the
  same one EarTrumpet uses). A Windows update can break it: yap then turns it
  off, says so on the page, and keeps everything else running. Outputs you
  hear, the cable your mic uses, and the outputs of your own mixes can't be
  chosen.

### Noise suppression

- New built-in effect: **Noise suppression** removes steady background noise,
  like fans, hum and air conditioning, while you talk and between words. It
  adds no delay. Pick **Light**, **Medium** or **Full**, or set exactly how far
  the noise is turned down. Its view shows your level over the last few
  seconds, with the noise it takes away in orange. It works on the mic chain
  only. See [docs/NOISE-SUPPRESSION.md](docs/NOISE-SUPPRESSION.md).
- The **Noisy room** starter preset now uses noise suppression.
- Ctrl+K › **Turn noise suppression on** or **off** switches it in the mic
  chain. When the chain has none, it adds one at full strength.
- Adding **Noise suppression** puts it right after the high-pass and before
  the gate, compressor and limiter, where it works best, instead of at the end
  of the chain. yap says where it went. Effects already in your chain don't
  move.
- Noise suppression has a **Mode**: **No delay** (the default) or **More
  removal · +20 ms**. More removal runs RNNoise inline: it clears more noise
  just after each word and keeps word starts whole, but your voice reaches
  everyone about 20 ms later, and your monitor too unless **Monitor hears**
  is set to **Skip slow effects**. It suits people who don't listen to
  themselves. The footer's delay and its **Delay** list count the extra
  delay, and the effect's row shows "+20 ms". Chains and presets saved before
  keep no delay.

### Voice-aware gate

- The gate can open **only for a voice**: set its new **Opens for** choice to
  **Voice only**, and a cough, a keyboard or a door no longer opens it. It
  uses noise suppression's voice check when noise suppression comes before
  the gate, at no extra cost. Without it, the gate runs its own voice check
  (about 0.5% of one core) and its description says so. It adds no delay; the
  trade is that the first word after a pause opens about 20 ms late. Gates
  open for any sound until you choose otherwise, and saved chains and presets
  don't change.

### Mic level

- The input meter shows a shaded **target band**, −18 to −10 dB: where your
  voice should peak when you talk normally, before any effect.
- **Talk for 5 seconds**: click the input meter (or Ctrl+K › **Check your mic
  level**) and talk as you normally do. yap measures your level and suggests
  turning your mic up or down by about so many dB, or says it's good. It also
  says when your mic clips before yap, when a compressor would help more than
  gain, and when the room between words is loud. It only suggests: you change
  the gain on your interface, in Windows, or with a Gain effect. The setup
  guide's mic step has the same check.

### Hotkeys

- **Global hotkeys** in the new **Settings › Hotkeys**: mute or unmute,
  **push to talk**, monitor on or off, stop all sounds, and a key for each
  soundboard pad. They work in every app, games and full-screen apps
  included, while yap's window is open (minimized is fine). None is set until
  you set one: click a row's button and press the key. Push to talk unmutes
  while the key is held and mutes again 200 ms after you let go, so the end
  of a word isn't cut. A pad's menu has **Set a hotkey…** too.
- A key that another app already uses, one already set for another action,
  or one of yap's own shortcuts (Ctrl+K, Ctrl+, and Ctrl+1 to Ctrl+5) is
  named under its row, and the key is left to its owner. A key that types
  (a letter, a number, Space) needs Ctrl, Alt or Win, so it keeps typing in
  other apps; function keys, Pause, Scroll Lock and the number pad can be
  used on their own.

### Delay

- **Where the delay comes from**: click the footer's delay (the output
  button) and its menu starts with **Delay**, which lists the input buffer,
  the pacing margin, each plugin and noise suppression, the output buffer, and
  the output device or the virtual cable. Hover a line for what it is.
  Figures worked out from buffer sizes rather than measured say "estimate",
  and the total says "about". The list also says what the total leaves out:
  Windows' rate conversion, the receiving app's own buffer, and the virtual
  cable until the delay has been measured.
- **Fast monitor**: **Monitor hears** in Settings › Audio picks what your
  headphones get. **Full chain** (the default, as before) is every effect,
  with your stream's delay. **Skip slow effects** stops before the first
  plugin that adds delay, such as a lookahead limiter, so you hear yourself
  sooner without those effects. **Mic only** is your mic with no effects, the
  quickest. Your stream, the cable and sound checks always get every effect.
  The line under the menu says how much sooner you hear yourself and what you
  leave out.

### Audio

- New in **Settings › Audio**: **Lock the Windows mic level**. Chat apps with
  automatic gain (and some games and drivers) move your microphone's Windows
  level while they run, which fights your effects. With the lock on, yap
  watches the level of the input it uses and puts it back, within a tenth of a
  second, whenever another app changes it. It holds the level the input has
  when you turn the lock on, and only while yap's microphone is on. To change
  the level yourself, turn the lock off first. It is off by default. The line
  under the switch says what it holds and how often it has put it back.
- When your microphone, the virtual cable and what other apps receive run at
  different sample rates, the cable card now says so: it lists the rate at
  each step and explains the cost. Every conversion adds a little delay and
  costs some quality, and a converted output can't use yap's shortest buffer
  or exclusive mode. It names the devices to set to 48 kHz in Windows sound
  settings; yap never changes Windows formats itself. When another cable
  already runs at your microphone's rate, a button switches yap to it. **Hide**
  keeps the hint away until the rates change.
- When a microphone or output keeps stopping a few seconds after it starts, yap
  now names it and says to unplug it and plug it back in, or switch it off and
  on. Its driver is stuck, and choosing another input doesn't fix that. This
  works the same for every driver, ASIO or not. yap then retries every 30
  seconds instead of every few, and starts again as soon as the device is
  plugged back in.

### ASIO buffer

- **ASIO buffer** under Settings › Audio engine: once your input runs on an
  ASIO driver, pick **Lowest** (the driver's smallest buffer), **Balanced**
  (the size set in the interface's own control panel) or **Safe** (the
  driver's largest). Each shows its size and delay. Balanced is the default
  and is what yap always used, so nothing changes until you pick another.
- yap stops the input before it changes the size and opens it again with the
  new one; it never changes a driver while it streams. Some interfaces then
  use the new size in every app, as if it was set in their control panel.
- yap watches for dropouts on the ASIO input. If they keep coming (three
  within half a minute), it suggests one step up, says how much delay that
  adds, and offers a button to use it.
- The soak tool takes `--asio-buffer lowest|balanced|safe`.

### Footer

- The output picker and the virtual mic status are one button. It names
  where yap sends its sound (the virtual cable, or your speakers or
  headphones), says whether other apps hear you, and shows the rate and
  delay. Its menu chooses the virtual mic or an output device; choosing a
  device while the virtual mic is on turns it off. Alt+O opens it. If you
  rearranged the footer, the button takes the old output picker's place.
- On the Headphones page, and in wide windows whenever headphone EQ is on,
  the footer has a headphone EQ button: on, off or not working, and what it
  plays from and to. Its menu turns it on and off, changes the source cable
  and the headphones, and opens the full device form. Alt+H opens it.
- Ctrl+K can turn the virtual mic off, switch cables, and turn headphone EQ
  on or off.

### Setup guide

- The guide covers the whole window, title bar and footer too, and blurs
  what is behind it. Its card and the other dialogs are opaque, so the page
  underneath no longer shows through in any theme or background.

### Presets

- **Start fresh** is the first built-in preset in the preset menu, Ctrl+K
  and the setup guide.

### Plugins

- When a plugin changes its delay while it plays, for example when you switch
  on its look-ahead or a higher-quality mode, yap's delay readout shows the
  new delay straight away. Before, it kept the old value until the chain was
  rebuilt.
- A plugin that delays your mic by more than about 2 ms shows how much, such
  as **+12 ms**, on its row in the chain, and the figure follows the plugin as
  it changes. Built-in effects add no delay, so their rows never show one.
- When such a plugin has its own low-latency mode that yap can find, such as
  **Zero latency**, **Lookahead** or **Linear phase**, its pane says which
  setting to change and what it costs. For a switch or a lookahead, one click
  changes it.
- A plugin that is switched off, or a bypassed chain, no longer counts towards
  the plugin delay in the mixer and the footer. It never delayed the audio.

## 1.1.0-a

Versions are shorter: `-a` marks an alpha, and each release raises the middle
number. 1.1.0-a follows 1.0.0-alpha.4, and installed copies of 1.0.0-alpha.2
or later update to it on their own.

### Setup guide

- New installs open a short setup guide: pick your mic, send yap to a virtual
  cable for other apps, choose a starting preset and decide whether to hear
  yourself. Every step can be skipped. Reopen it from the yap menu or with
  Ctrl+K › **Show setup guide**. Copies updated from an alpha don't show it.

### Input channels

- A mic on one input of an interface with two or more inputs is now heard in
  both ears. yap takes **Mono · Input 1** by default; pick another input,
  **Mono · Both mixed** or **Stereo** from the status menu under
  **Input channels**, or in **Settings › Audio**.

### Headphone EQ

- A second effect chain for everything you hear: music, games, calls and your
  own monitor. Pick **Headphones** from the **Mic** heading or press Ctrl+4.
  It needs a spare virtual cable, not the one your mic uses. yap makes that
  cable the Windows output while headphone EQ is on, and puts your old output
  back when you turn it off or quit. The headphone chain takes yap's built-in
  effects; plugins stay on the mic chain.
- The cable meter shows silence while yap is muted.

### Layout

- The footer controls are one transport you can rearrange; the status card
  stays put.
- Effects and plugins ease in and out of the chain. Windows' animation
  setting turns this off.
- Thicker meters, a shorter command palette, a deeper window tint, and
  Settings tabs that fit narrow windows.

### Removed

- The **Gradient** background. Copies that used it switch to Acrylic, or to
  Solid where Acrylic isn't available.
- The effect list density setting.

## 1.0.0-alpha.4

### Soundboard

- The mixer's heading is now a switcher between three pages: **Effects**,
  **Soundboard** and **App audio**. Ctrl+1, Ctrl+2 and Ctrl+3 go straight to
  each, and Ctrl+K finds them too.
- **Soundboard** plays sounds into your mic. Add MP3, WAV, M4A, FLAC, OGG and
  other files with **Add sounds** or by dropping them on the page. yap keeps a
  WAV copy in its own folder, so the list survives the original moving.
  Click a pad, or press 1 to 9, to play it; Esc or **Stop all** stops them. A
  bar along the pad shows how far it has played.
- Each pad's menu opens **Trim, rename and volume**: drag the handles on the
  waveform to choose what plays, preview it on your own speakers, rename it
  and set its volume from -24 to +12 dB. Pads can also be moved and removed.
  The soundboard has its own volume slider. Your monitor hears the
  soundboard, so you know what everyone else hears.

### App audio

- **App audio** sends other apps' sound into your mic, such as music or a game
  for your stream. Each app playing sound is listed with its own icon, a
  switch, a volume and a level meter. Your choices are kept, and an app rejoins your mic when it restarts.
  Your monitor doesn't play app audio, so it doesn't echo what you already
  hear. Needs Windows 10 version 2004 or later.

### Layout

- Messages such as **Plugins resumed** and **No updates found** appear in the
  title bar and fade after a few seconds.
- The yap logo shows whether the audio engine is on: green while it runs,
  amber while it reconnects and white when it is off. The separate status dot
  is gone, and **Restart to update** sits where it was.
- The virtual mic status moved into the stream status button in the footer,
  with the sample rate and latency under it. Its menu holds the virtual mic,
  devices, monitor and engine controls. Footer controls share one height and
  rounding.
- The level meters in the footer are wider, and the input and output icons
  sit inside their pickers.
- Start and Stop come first in the footer, then Mute, then Monitor at the far
  right.
- The effect editor's heading no longer repeats the effect's icon, which is
  beside it in the chain list.
- Knobs are redrawn as flat hardware encoders: a ring of dots that light from
  zero to the value in the parameter's colour, with a brighter dot at the
  default, and a plain cap with a notch that takes that colour while you turn
  it. Names are small spaced capitals and values use fixed-width digits, so
  they hold still while they change.

## 1.0.0-alpha.3

- The same as 1.0.0-alpha.2, under a higher version number. Copies built as
  1.0.0-alpha.2 before its release can now update to it with **Check now**.

## 1.0.0-alpha.2

### Updates

- An installed yap updates itself. It checks GitHub Releases shortly after it
  starts and every 6 hours, downloads a newer installer in the background and
  checks it against the SHA-256 that GitHub publishes for it. Then a
  **Restart to update** button appears in the title bar. Click it to update
  and reopen yap, or carry on and the update installs silently when you quit.
  People on a pre-release get pre-releases; people on a stable version get
  only stable ones. Turn it off with **Settings › About › Update
  automatically**, or check by hand with **Check now**. A copy run from a build
  folder doesn't update itself.
- Settings saved by an earlier version load with each newer setting at its
  default, so automatic updates start on for people coming from
  1.0.0-alpha.1. Before, a setting missing from the file loaded as off or 0.

### Mixer

- **Ctrl+K** opens one search over everything: the effects in your chain,
  built-in effects and plugins to add, your presets and the built-in ones,
  Start, Stop, Mute and Monitor, input and output devices, the virtual
  microphone and each Settings page. Arrow keys move, Enter runs, Esc closes.
- The preset dropdown runs the width of the effects column. Your presets come
  first, then a **Built-in** submenu: Clean voice, Broadcast, Podcast, Noisy
  room, Game chat and Start fresh. They use only yap's own effects, so they
  work without plugins, and saving one keeps your own copy. The dropdown also
  saves the current chain and opens preset management, and it shows the last
  preset you loaded after a restart.
- The virtual microphone button beside the output picker is now labelled
  **Virtual mic**, with a dot that is green while other apps hear yap, amber
  when it needs attention and empty when it is off. Footer controls are evenly
  spaced.
- Knobs that go below and above zero point straight up at 0, even when the
  range is lopsided (such as −60 to +24 dB).
- The title bar has only the yap menu. Settings is in that menu (or press
  Ctrl+,), and a back arrow in Settings returns to the mixer.
- The footer is one slim row: the In and Out meters, the input and output
  pickers, the stream status when there is room, and the transport as icons
  (Monitor, Mute, Start, Stop, named in their tooltips). The narrowest windows
  keep input and output in the Routing tab.
- Settings is one centred column of grouped rows, each with what it does on the
  left and its control on the right. Choices with a few options are
  side-by-side buttons instead of dropdowns, the window tint is a row of colour
  dots, and on/off options are switches. Audio settings take effect as you
  change them, so there is no Apply button.
- Cards no longer have an outline and sit more softly on the window.
- Every Settings tab is the same width and centred; the Plugins tab no longer
  sits off to the right. Section names are in sentence case (Look, Audio
  engine, Plugin library) instead of spaced-out capitals. The virtual
  microphone card no longer repeats its section's name, and the plugin count
  is shown once, above the list; the line under **Plugin library** says what
  the last scan did.
- The plugin library's Vendor and Type headings line up with their columns.
- The yap menu has **Check for updates**. It shows **Up to date** after a check,
  and becomes **Restart to update** once an update is downloaded.
- The editor header has an info button beside Pop out. It explains what the
  effect does, every gesture for its graph and knobs (for example Alt+drag
  for a dynamic band's range), and the shortcuts that work anywhere in yap.
  The long gesture line under the EQ graph is now one short sentence.
- The EQ's band controls head the knob panel, so a band and its knobs read as
  one unit. Shape is a row of small response-curve icons (the chosen one drawn
  in the band's colour), cuts get a 6–48 dB/oct slope row, other shapes a
  **Static | Dynamic** choice, and power (in the band's colour while on) and
  delete sit at the end. The band drop-down and shape list are gone, and a
  dynamic band's pill shows its frequency followed by **D**.
- The other built-in effects get the same header above their knobs: the
  compressor's **Mix** (Dry, 25, 50, 75, Wet), the limiter's **Style**, the
  gain's quick levels and the high-pass slope, as small segmented rows instead
  of separate bars. The compressor's mix is also a knob beside the others, so
  any amount can be set.
- Under the compressor and gate graphs, a sentence says what the settings do,
  for example "Above -24 dB your voice is turned down 4:1, then raised 4 dB."
  The graphs are titled **Level in → level out**.
- The yap menu and the footer's quick menu no longer leave a gap on the left:
  Monitor, Mute output and Bypass all effects have icons and show **On** at the
  right while on.
- Pop out in the editor header is an icon.
- Add Effect opens a searchable panel inside the mixer, with a scrollable list
  that fits compact windows. Close it with Escape or the close button.
- The limiter shows **Your level · last 5 seconds**: your voice after
  **Loudness**, the line at **Max level**, and in orange how much was held down
  to stay under it. Drag the line to set the max level. A sentence says what the
  settings do (for example "Raises your voice by 8 dB, then holds every peak
  under -1 dB, so it never clips"), and a pill says **Holding down 4.2 dB** or
  **Under the line**. **Style** sets all three knobs in one click: Safety (no
  boost, only catches peaks), Even, Loud and Maximum. The knobs are named
  **Loudness**, **Max level** and **Recovery** instead of drive, ceiling and
  release.
- Add Effect starts with **Favorites**, then the built-in effects, **Recently
  used** and **All plugins**. A search lists matching built-in effects and
  plugins, favorites first. Right-click a plugin, or use its ⋯, to favorite or
  hide it, or to add one of its other builds. Plugins found by the last scan
  are marked **New** until you use them. When plugin files changed since the
  last scan, the footer says how many and scans them in one click. All plugins
  are listed, up to 400 per section, instead of stopping at the first few.
- While Add Effect is open in a narrow window, the footer's preset row steps
  aside, so the effect list keeps its room.
- Preset management opens in the window, with room to scroll through the
  saved presets and JSON controls.
- Audio and Plugin settings stack controls at narrow widths. Engine errors
  and Reconnect are available in both the mixer and Settings.
- Resizing the window is smoother. The effect editor's graph keeps its lines,
  labels and band nodes and moves them instead of rebuilding them on every
  frame; the editor header and layout change only when the window crosses a
  breakpoint; and the interface scale is applied as the window lays out, so
  the content no longer trails a growing edge. With a docked eight-band EQ, a
  width drag runs at about 60 frames per second instead of 31
  (`bench/resize.ps1`).
- The Routing view of narrow windows is a full audio settings page, like a
  DAW's. **Input and output** has the devices, the input channel (all or one)
  and an output level slider (double-click for 0 dB). **Monitoring** turns
  monitoring on and picks its device. **Audio engine** switches between Auto
  and Custom; Custom shows the smallest-buffer, ASIO and safety-margin options,
  and there are buttons to refresh devices, open the ASIO panel and go to the
  rest of the audio settings. **Stream** shows what is running: sample rate,
  each device's channels, period and mode (shared, exclusive or ASIO), the
  delay including plugins, and any dropouts. The controls change the same
  settings as **Settings › Audio**.
- The footer of narrow windows is smaller: slimmer **In** and **Out** meters,
  side by side when they fit, and one row of presets and transport icons.
  Stream details and counters are in the Routing view's **Stream** card.

### Audio

- The compressor has one-tap styles (Gentle, Vocal, Broadcast, Squash and
  Peaks) and **Auto** makeup, which brings a speaking voice back to the level
  it went in at and follows the threshold and ratio while it is on. Threshold
  runs from −60 to 0 dB, a ratio of 20 shows as ∞:1, and makeup ranges from
  −12 to +24 dB.
- Output peak protection catches overload from effect boosts or output gain
  before audio reaches the device, with no extra buffering.
- Exclusive audio rounds correctly when a device stores 24-bit PCM in
  32-bit samples.
- Lower delay. New audio reaches the output as soon as it arrives. A backlog at
  the start is no longer played, and the delay then settles at the least your
  devices can sustain without gaps.
- A busy computer no longer leaves the delay high for minutes. If the output
  stalls in the first second, the audio that piles up is skipped, as it is
  later on.
- The treble no longer fades in and out. The resampler that follows the clocks
  of two devices cut 18 kHz by between 0 and 5 dB as it drifted, 2 dB on
  average, and is now flat to 19 kHz.
- **Settings › Audio › Audio engine › Custom › Lowest delay (exclusive mode)**
  can take the input, and a virtual cable's output, for yap alone. Periods a
  device doesn't really keep are detected and not used. Both are off by default.
- The delay shown is now measured and includes plugin latency. It can be higher
  than the old figure, which only added up buffers.
- The delay shown for a virtual cable no longer reads about 17 ms too high. A
  cable's own clock is off by tens of milliseconds, so yap counts the cable as
  one 10 ms block instead, which is within 3 ms of what apps recording the
  cable get.
- **Settings › Audio › Audio engine** is Auto by default: yap chooses the
  options, as before. Choose Custom to set them yourself: the smallest shared
  buffers, ASIO, exclusive mode, a safety margin (0 to 50 ms), and whether the
  delay to a virtual cable is estimated or measured. Measure records the
  cable's other side, as a chat app would, and shows the exact delay while you
  talk. Switching back to Auto keeps your Custom choices for later. Settings
  from earlier versions stay Custom if they differed from Auto.
- yap finds your input again when Windows gives it a new ID or renumbers it
  ("2- Focusrite"). It now remembers each device's name beside its ID, and
  settings from earlier versions gain the names the next time the devices are
  present. If the input is unplugged, or two connected devices share its name,
  yap uses the Windows default input meanwhile and says so in the mixer. It
  switches back when your input returns. Missing outputs are not swapped for
  another device, so your voice never plays through speakers you didn't pick.
- Exclusive mode is used only at the device's own sample rate. A virtual cable
  in exclusive mode could run at the input's rate, 96 kHz for example, while
  apps recording it expected 48 kHz, so they heard garbled audio. yap now uses
  shared mode for that device, lets Windows convert the rate, and says why
  under **Settings › Audio**.
- You choose the ASIO driver. **Settings › Audio › ASIO driver for the input**
  lists every installed driver, such as ASIO4ALL, FlexASIO or an interface's
  own, and the note under it says how much input delay the driver reports.
  Generic drivers can add a lot: FL Studio ASIO reported 59 ms here, against
  37 ms in all through Windows.
- When yap declines an ASIO driver because its buffer would add delay, it
  names the driver and its buffer. **Open ASIO control panel** opens the driver's
  own settings, and **Try ASIO again** picks up a smaller buffer. To trade delay
  for the driver's own timing, turn on **Audio engine › Custom › Use ASIO even
  when its buffer is longer than Windows'**. It is off by default.

### Plugins

- **VST2 plugins** load too. Scans look at `.dll` files and the usual VST2
  folders as well as `.vst3`. Many `.dll` files are VST3 plugins with an older
  name, such as FabFilter and Tube-Tech; yap now finds them. When a plugin is
  installed as both, the VST3 is used. VST2 shell plugins, which hold several
  plugins in one file, aren't supported yet.
- Plugin search ignores spaces, dashes and dots: "proq" finds Pro-Q and
  "tubetech" finds Tube-Tech.
- Plugins you added recently are listed first in Add effect and in Ctrl+K.
- yap's parameter list for a plugin gives each parameter a control that suits
  it: a switch for on/off parameters, ‹ › arrows for short lists such as Key
  and Scale (the mouse wheel steps through them too), and a slider for the
  rest. A dot marks values that differ from the plugin's default. Double-click
  a row, or right-click it, to reset it. **Changed** lists only those
  parameters, and the **⋯** menu resets them all, shows editor-only and MIDI
  parameters and opens the plugin's own window. Wide panes show two columns.
- Plugin editors fit the window. They are never stretched, they shrink when the
  plugin supports it, and otherwise yap's window grows to show them in full.
- **Pop out** and **Dock** move the plugin's own window, so it doesn't reload or
  flicker. It reopens where you left it.
- Switching presets is much faster, and no longer leaks memory and handles with
  plugins that don't clean up after themselves.
- Scanning works with older preferences that have no saved plugin folders. A
  failed plugin inspection can be skipped while the scan continues.
- Mono plugins and mono-in, stereo-out plugins load instead of being refused.
  A mono input gets both sides mixed, and a mono output plays on both sides.
- The plugin library shows what happened the first time yap used each
  plugin: how long it took to load, the latency it reported, its bus layout
  and whether its editor fit. A plugin is recorded again after it is updated.
- Plugins are recognised as one plugin with their builds. Waves' **Mono**,
  **Stereo** and **Mono/Stereo** versions are one row, and yap adds the build
  that suits a voice first (mono in, stereo out, then stereo, then mono); the
  others are in the row's menu. Surround builds (5.0, 5.1, 7.1, Quad, AmbiX)
  are left out of Add effect and listed under **Surround** in the library. With
  the Waves bundle installed, 638 effects become 272 plugins.
- Scanning only opens plugin files that are new or changed since the last scan,
  and opens several at once. On a machine with 18 plugin files a first scan takes
  about 5–7 s, and a scan with nothing changed takes 3 s and opens no plugins.
  **Rescan all** opens every file again. A file that failed is always tried
  again.
- Folders an uninstaller left behind (a `.vst3` folder with no plugin inside)
  are listed apart as leftover folders instead of as failed plugins.
- When a plugin cannot be opened, the library says why in plain words, for
  example that it needs a Visual C++ runtime that is not installed, that it
  is not a 64-bit Windows plugin, or that it crashed while opening, and what
  usually fixes it.
- At startup yap compares the plugin folders with the last scan, without
  opening any plugin. Uninstalled plugins disappear, and new or updated files
  are offered for a scan. yap doesn't scan on its own, so plugins aren't loaded
  while you're on a call.
- The plugin library in Settings has **All**, **Favorites**, **Hidden** and
  **Surround** filters, a star on each plugin, and a menu to hide or show it,
  show its file in File Explorer or copy the file's path. Favorites, hidden
  plugins and recent use are kept in `plugin-library.json`.

### Other apps (virtual microphone)

- Once the cable is set up, **Check that Discord can hear you** listens to the
  cable the way a chat app does while you talk, and says whether your voice
  arrives and how late. It asks you to unmute or speak if there is nothing to
  hear yet.

### Support

- **Settings › About › Copy diagnostics** copies a plain-text report: Windows
  version, devices and their formats, the buffer plan, underrun and glitch
  counters, the effects chain and the plugins yap has loaded. It holds no
  audio, replaces your user folder with `%USERPROFILE%`, and is only put on the
  clipboard. Nothing is sent anywhere.
- [docs/CLEAN-VM-CHECK.md](docs/CLEAN-VM-CHECK.md) is a checklist for trying a
  release on a clean Windows 11 virtual machine before publishing it.

## 1.0.0-alpha.1

First public alpha. Expect rough edges, and please report what breaks.

### Mixer

- One toolbar in the title bar holds the name, Input, Output, the virtual
  microphone button, presets and Settings. Medium windows move Input and
  Output to a row below; narrow windows show **Effects**, **Editor** and
  **Routing** one at a time, chosen with a segmented control.
- The effect list sits on the window like a sidebar: solid effect icons, an
  on/off switch per effect, and actions that appear on hover. The editor pane
  and Settings cards use a translucent glass style.
- Transport buttons keep only their icons on narrow windows.

### Plugins

- Docked plugin editors draw above the rest of the window.

### Audio

- Input, Output and monitoring that are set to the Windows default switch when
  you change the default device in Windows. Devices you picked explicitly stay
  put. A monitor that fails to start retries less often each time.

### Other apps (virtual microphone)

- The button beside **Output** lists every virtual cable Windows has, marks the
  one in use (green when other apps hear yap, amber when something needs
  attention) and switches in one click, turning a cable on first if needed.
  **Stop sending to other apps** returns Output to the device used before.
- Turning a cable on keeps your Windows default speaker and microphone. yap
  restores only the defaults that moved onto the cable, and leaves defaults you
  changed yourself alone.
- The setup card reports an unplugged input instead of a working route, warns
  when yap's Input is the cable's own microphone, and offers **Choose input**.
  It waits briefly after Windows device changes before refreshing, so it doesn't
  show a half-updated state.
- **Cable setup options** has help for the Steam audio driver, VB-CABLE and
  Windows test signing.

### Tray

- The tray menu is a Windows 11 style flyout on a Mica backdrop. It has a
  status header, switches for mute, monitoring and chain bypass, pages for
  input, output and presets, and keyboard navigation. With a screen reader or
  high contrast on, the native menu is used instead.
- A switch flips as soon as you click it and then resyncs with the engine, so a
  change the engine refuses doesn't stick.
- The tooltip shows the audio status.

### Startup

- yap opens faster. Release builds are precompiled, the audio engine starts
  while the window loads, and yap no longer waits for an engine that isn't
  running.
- The window opens at its saved size instead of changing size after it appears.

### Packaging

- The installer looks for the .NET 10 runtime where it is installed, so it no
  longer says the runtime is missing when it is there.
- The executables are `yap.exe` and `yap-engine.exe`, published by wired-in.
  The installer removes the old `MicChain.exe` and `micchain-engine.exe` from
  earlier builds. Settings stay in `%APPDATA%\MicChain`.
- The installer and binaries are not code-signed yet.

### Tools

- `bench/launch-close.ps1` times opening and closing yap, and
  `tools/verify-relaunch.ps1` checks that yap opens again right after closing.
- The UI checks always use yap's main window. They could pick a temporary
  startup window instead, so their close request never reached yap.
- `tools/stop-yap.ps1` asks the engine to shut down cleanly instead of killing
  it.
