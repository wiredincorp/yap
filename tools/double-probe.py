"""Counts how many times one app's sound reaches a device while yap runs.

Starts an engine of its own (own pipe, settings in memory, no tray icon), plays
a quiet tick once a second from a process of its own on an output nobody hears,
and records that output's loopback. Heard once is right; twice is the doubling.

    python tools/double-probe.py ENGINE.EXE [--case you|others|elsewhere] [--seconds 6]

you        yap's monitor plays where the app already plays
others     yap's main output is where the app already plays
elsewhere  the monitor is on another device than the app: its copy must stay

Needs numpy and PyAudioWPatch, and a playback device nobody listens to, such as
"Loop-back 1/2" on an Audient EVO. What reaches it is recorded by Windows'
loopback. The other devices only get silence, and the user's own engine is not
touched.
"""
import argparse, json, os, subprocess, sys, time
import numpy as np
import pyaudiowpatch as audio

RATE = 48000
BIN = 24
FLAGS = 0x08000000  # CREATE_NO_WINDOW


def wasapi(audio_api, name, loopback):
    """The WASAPI playback device, or its loopback recording."""
    api = audio_api.get_host_api_info_by_type(audio.paWASAPI)["index"]
    for index in range(audio_api.get_device_count()):
        device = audio_api.get_device_info_by_index(index)
        if device["hostApi"] == api and name in device["name"] \
                and device["isLoopbackDevice"] == loopback \
                and (loopback or device["maxOutputChannels"] >= 2):
            return index
    sys.exit(f"no playback device named {name}")


class Engine:
    def __init__(self, path):
        self.pipe = rf"\\.\pipe\yap-double-probe-{os.getpid()}"
        # Through a shell that ends at once: an engine that belongs to this
        # process would be recorded as part of the app.
        subprocess.run(["cmd", "/c", "start", "", "/b", path, "--pipe", self.pipe, "--ephemeral"],
                       creationflags=FLAGS, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                self.file = open(self.pipe, "r+b", buffering=0)
                break
            except OSError:
                time.sleep(0.1)
        else:
            sys.exit("the engine did not answer")
        self.rest, self.count = b"", 0

    def ask(self, method, **params):
        self.count += 1
        line = {"id": self.count, "method": method, "params": params}
        self.file.write((json.dumps(line) + "\n").encode())
        while True:
            while b"\n" not in self.rest:
                self.rest += self.file.read(65536)
            line, self.rest = self.rest.split(b"\n", 1)
            answer = json.loads(line)
            if answer.get("id") == self.count:
                if "error" in answer:
                    sys.exit(f"{method}: {answer['error']}")
                return answer["result"]


def tick():
    rng = np.random.default_rng(7)
    burst = rng.uniform(-1, 1, 240) * np.hanning(240)
    second = np.zeros(RATE, np.float32)
    second[:240] = burst * 0.1
    return burst, second


def arrivals(recorded, burst):
    """When the tick arrives, in ms after it is loudest, and how loud."""
    found = np.abs(np.correlate(recorded, burst, "valid"))
    usable = len(found) // RATE * RATE
    # Half a millisecond at a time: yap's copy has a clock of its own and drifts.
    bins = found[:usable].reshape(-1, RATE // BIN, BIN).max(axis=2)
    shape = np.median(bins, axis=0)
    top, times = shape.max(), []
    if top < 1e-3:
        return top, []
    middle = len(shape) // 2
    shape = np.roll(shape, middle - int(np.argmax(shape)))
    for at in np.argsort(shape)[::-1]:
        if shape[at] < top * 0.2:
            break
        ms = (at - middle) * BIN / RATE * 1000
        if all(abs(ms - other) > 5 for other, _ in times):
            times.append((ms, shape[at] / top))
    return top, sorted(times)


def play_ticks(name, level):
    """The app: plays until its input is closed. A process of its own, because
    Windows lists one that records a device's loopback as playing there."""
    second = tick()[1] * level
    at = [0]
    def play(_data, frames, *_):
        index = (at[0] + np.arange(frames)) % RATE
        at[0] += frames
        return np.repeat(second[index][:, None], 2, axis=1).tobytes(), audio.paContinue
    sound = audio.PyAudio()
    stream = sound.open(RATE, 2, audio.paFloat32, output=True, stream_callback=play,
                        output_device_index=wasapi(sound, name, False))
    sys.stdin.read()
    stream.close()
    sound.terminate()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("engine")
    parser.add_argument("--case", default="you", choices=["you", "others", "elsewhere"])
    parser.add_argument("--seconds", type=int, default=6)
    parser.add_argument("--quiet", default="Loop-back 1/2")
    parser.add_argument("--silent", default="Line 3/4", help="gets only silence")
    options = parser.parse_args()
    burst, _ = tick()
    app = None
    engine = Engine(options.engine)
    try:
        devices = engine.ask("devices.list")["devices"]
        def find(flow, name):
            return next(d["id"] for d in devices if d["flow"] == flow and name in d["name"])
        quiet, silent = find("render", options.quiet), find("render", options.silent)
        mic = next(d["id"] for d in devices if d["flow"] == "capture" and "Steam" in d["name"])
        engine.ask("channels.set", id="mic", stream=0.0, monitor=0.0)
        others = options.case == "others"
        # "elsewhere" records the monitor while the app plays to the silent
        # output, where the tick is too quiet to matter.
        played = options.silent if options.case == "elsewhere" else options.quiet
        level = 0.02 if options.case == "elsewhere" else 1.0
        engine.ask("audio.configure", captureDeviceId=mic, asio=False, muted=False,
                   renderDeviceId=quiet if others else silent,
                   monitorEnabled=not others, monitorDeviceId=quiet)
        engine.ask("audio.start")
        player = os.path.join(os.path.dirname(sys.executable), "pythonw.exe")
        app = subprocess.Popen([player, __file__, "--play", played, str(level)],
                               stdin=subprocess.PIPE)
        heard = []
        def record(data, *_):
            heard.append(np.frombuffer(data, np.float32).reshape(-1, 2)[:, 0].copy())
            return None, audio.paContinue
        sound = audio.PyAudio()
        stream = sound.open(RATE, 2, audio.paFloat32, input=True, stream_callback=record,
                            input_device_index=wasapi(sound, options.quiet, True))
        time.sleep(2)
        heard.clear()
        exe = os.path.basename(player)
        engine.ask("apps.set", exe=exe, name="Probe", enabled=True,
                   stream=1.0 if others else 0.0, monitor=0.0 if others else 1.0)
        if options.case == "elsewhere":
            channel = next(c for c in engine.ask("channels.list")["channels"] if c["name"] == "Probe")
            engine.ask("apps.set", exe=exe, gain=4.0)
            engine.ask("channels.set", id=channel["id"], level=4.0)
        time.sleep(4)
        # The app must not double for a moment either, while yap finds out.
        first = np.concatenate(heard)
        heard.clear()
        time.sleep(options.seconds)
        state = engine.ask("audio.getState")
        channels = engine.ask("channels.list")["channels"]
        stream.close()
        sound.terminate()
        top, times = arrivals(np.concatenate(heard), burst)
        channel = next(c for c in channels if c["name"] == "Probe")
        print(json.dumps({
            "case": options.case, "status": state["status"], "monitorError": state["monitorError"],
            "channel": {k: channel.get(k) for k in ("stream", "monitor", "held", "peak")},
            "loudest": round(float(top), 4),
            "heardTimes": len(times),
            "doubledSecondsAtFirst": sum(
                len(arrivals(first[at:at + RATE + len(burst)], burst)[1]) > 1
                for at in range(0, len(first) - RATE - len(burst), RATE)),
            "arrivals": [f"{ms:+.1f} ms at {level:.0%}" for ms, level in times]}, indent=1))
    finally:
        if app:
            app.stdin.close()
            app.wait(5)
        try:
            engine.ask("engine.shutdown")
        except (OSError, SystemExit) as error:
            print(f"the probe's engine did not answer: {error}", file=sys.stderr)


if sys.argv[1:2] == ["--play"]:
    play_ticks(sys.argv[2], float(sys.argv[3]))
else:
    main()
