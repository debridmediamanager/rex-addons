# TrueHD mute fix for Kodi 23

This is a **Kodi source patch**. Installing the rex plugin alone cannot change how the player decodes audio. The patch also works for an ordinary Kodi EDL. It needs no server changes.

Use [Kodi PR 30130 at aa4297c8](https://github.com/xbmc/xbmc/tree/aa4297c8634efbf83f7720a0d2d8987831b83957) as the base. That revision already supports EDLPath and experimental IEC TrueHD passthrough silence. The patch fixes the separate software decoder path. It keeps TrueHD packets flowing through FFmpeg and replaces the decoded output of a muted packet with silence. Each frame carries its own mute decision through decoder buffering. Hard cuts and preroll keep their existing behavior.

The mute boundaries follow Kodi's packet timestamps. Music, voices and effects all go silent together. Decoding to PCM cannot deliver Atmos objects to a receiver. The base revision handles compatible IEC passthrough using pause bursts over entire MAT frames. RAW passthrough still drops packets. **Receiver lock, audible transitions and Android playback of the patched build require device testing.**

## Reproduce

From this directory on a disposable build host, use a separate source directory. The regression needs Python 3.9+, Git, a C++20 compiler, FFmpeg with the TrueHD encoder, and the development libraries for libavformat, libavcodec and libavutil. It compiles sections of the specified Kodi checkout, so use a trusted checkout.

```sh
base=aa4297c8634efbf83f7720a0d2d8987831b83957
work=$(mktemp -d)
curl -fL "https://codeload.github.com/xbmc/xbmc/tar.gz/$base" -o "$work/kodi.tar.gz"
mkdir "$work/src"
tar -xf "$work/kodi.tar.gz" -C "$work/src" --strip-components=1
python3 test_decode.py "$work/src"
```

The first invocation should fail on the generated 5.1 tones with missing or changed samples outside the mute. Then apply the patch.

```sh
git -C "$work/src" apply --check "$PWD/decoded.patch"
git -C "$work/src" apply "$PWD/decoded.patch"
python3 test_decode.py "$work/src"
```

Expect zero missing muted samples, missing unmuted samples, changed unmuted samples and leaks. To exercise recordings, append the paths of local Matroska files with a TrueHD audio track and at least six seconds of audio starting near zero. The harness expects one access unit per packet, as in the tested files. The [Atmos sample notes](../fixtures/README.md) identify the two additional inputs.

The [fixture](truehd.txt) contains the two actual mute ranges, seek and decoder messages logged by Kodi d1c9a25982 on Android TV during a generated 5.1 playback test on December 13, 2026. Paths and process addresses were removed. The test replays the packet decision and FFmpeg code with a simulated queue, seeks to 1.3 seconds and into a mute, and checks every output channel against a separate decode. It also checks the IEC timing decision, RAW fallback, and changes of codec mode. It does not open an audio device.

To run the change in Kodi, build the patched source using its [Android](https://github.com/xbmc/xbmc/blob/aa4297c8634efbf83f7720a0d2d8987831b83957/docs/README.Android.md) or [Linux](https://github.com/xbmc/xbmc/blob/aa4297c8634efbf83f7720a0d2d8987831b83957/docs/README.Linux.md) instructions. Use the same [plugin](../README.md#kodi-video-plugin). Compare the same file with edits off and on, rewind through each mute, then test direct HDMI separately with the receiver reporting the expected format.

The Kodi patch and C++ test template are licensed under GPL-2.0-or-later, consistent with the affected Kodi files.
