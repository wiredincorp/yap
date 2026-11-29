# Microsoft sample provenance

This kernel component derives from `audio/simpleaudiosample/Source` in
[microsoft/Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples/tree/d49bb7d72f3651952b2b6e4ad28d14fe2247eb69/audio/simpleaudiosample).
Pinned commit: `d49bb7d72f3651952b2b6e4ad28d14fe2247eb69`.

The Microsoft Public License is preserved verbatim in
[LICENSE-MS-PL.txt](LICENSE-MS-PL.txt). Microsoft copyright notices are retained.
Source under this directory, including sample modifications, is distributed
under that license. The independent `driver/shared` transport and clock code,
user-mode tests and PowerShell tooling retain their MIT OR Apache-2.0 notices.
None of this component is linked into the Rust engine or WinUI application.

Imported: sample `Main`, `Filters`, `Inc`, and the `hw`/`kshelper` utilities.
Not imported: audio file writer, sine generator, sample project/solution files,
sample packaging project or sample version resource. `YapVirtualMic.vcxproj`
replaces the multi-project sample build.

Main changes:

- Adapter-owned bounded mono PCM queue with spinlock serialization between
  render and capture; no private IOCTL or user/kernel mapping protocol.
- Real render input replaces test tones and file dumps. Consumed render bytes
  are cleared; capture shortages write zeroes.
- 48 kHz PCM16 stereo render and mono capture, default/raw capture modes.
- QPC-derived whole-frame movement, fractional carry, bounded gap handling and
  packet counts derived from elapsed position.
- Synchronous timer teardown before freeing buffers or referenced objects;
  notification list edits serialized with callbacks.
- Bounded buffer allocation, map-failure handling and tightened format checks.
- Direct topology paths without fake hardware mute/volume or physical mic
  geometry/sensitivity advertising. Windows software controls remain separate.
- Own hardware ID `ROOT\YapVirtualMic`, service/package names, product GUID,
  endpoint friendly names and package version `0.1.0.0`.

Compilation and INF checks are development evidence, not a claim of safe runtime
operation, WHCP certification, Microsoft signing or installation acceptance.
