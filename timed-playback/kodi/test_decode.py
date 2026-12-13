"""Replay the actual Kodi mute decision and FFmpeg codec blocks against TrueHD.

Usage: python3 test_decode.py KODI_CHECKOUT [FILE.mkv ...]
Requires a C++20 compiler and FFmpeg development libraries. No Kodi GUI or HDMI.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path


def section(text, start, end):
    body = text.split(start, 1)[1]
    if end not in body:
        raise ValueError(f"unrecognized Kodi code after {start}")
    return body.split(end, 1)[0]


def build(root, out):
    player = root / "xbmc/cores/VideoPlayer"
    source = (player / "VideoPlayer.cpp").read_text()
    worker = (player / "VideoPlayerAudio.cpp").read_text()
    codec = (player / "DVDCodecs/Audio/DVDAudioCodecFFmpeg.cpp").read_text()
    # The input queue and the audio device are stand-ins. Take both decisions
    # and the codec changes from the tree under test, including before the fix.
    log = Path(__file__).with_name("truehd.txt").read_text()
    windows = re.findall(r"Added MUTE edit \[00:00:(\d+\.\d+) - 00:00:(\d+\.\d+)\]", log)
    assert len(windows) == 2
    api = (player / "DVDCodecs/Audio/DVDAudioCodecFFmpeg.h").read_text()
    pieces = {
        "CAPABILITY": section(
            api, "bool SupportsDecodedMute() const override", "AEAudioFormat GetFormat()"
        )
        if "SupportsDecodedMute()" in api
        else "{ return false; }",
        "IEC": section(
            worker,
            "bool silence = false;",
            "int framesOutput = m_audioSink.AddPackets(audioframe, silence);",
        ),
        "WINDOW_EDITS": ", ".join(
            f"EDL::Edit{{{round(float(a) * 1000)}ms, {round(float(b) * 1000)}ms, EDL::Action::MUTE}}"
            for a, b in windows
        ),
        "WINDOWS": " || ".join(
            f"({round(float(a) * 1000)} <= ms && ms < {round(float(b) * 1000)})" for a, b in windows
        ),
        "SEEK": re.search(r"demuxer seek to: (\d+)\.", log).group(1),
        "DECIDE": section(
            source,
            "const auto hasEdit = m_Edl.InEdit(GetEdlTime(m_CurrentAudio));",
            "\n  }\n\n  m_VideoPlayerAudio->SendMessage",
        ),
        "DROP": section(
            worker,
            "GetPacketDrop();",
            "\n      {\n        if (m_syncState != IDVDStreamPlayer::SYNC_STARTING",
        ),
        "SETUP": section(
            codec, "m_pCodecContext->workaround_bugs = 1;", "#if LIBAVCODEC_VERSION_MAJOR"
        ),
        "SEND": section(
            codec,
            "avpkt->side_data_elems = packet.iSideDataElems;",
            "int ret = avcodec_send_packet",
        ),
        "RECEIVE": section(codec, "if (!ret)\n  {", "if (m_pFrame->nb_side_data)"),
    }
    body = Path(__file__).with_name("decode.cpp.in").read_text()
    for name, value in pieces.items():
        body = body.replace("@" + name + "@", value)
    subprocess.run(
        [
            "c++",
            "-std=c++20",
            "-UNDEBUG",
            "-I",
            root / "xbmc",
            "-x",
            "c++",
            "-",
            "-o",
            out,
            "-lavformat",
            "-lavcodec",
            "-lavutil",
        ],
        input=body.encode(),
        check=True,
    )


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    with tempfile.TemporaryDirectory() as work:
        exe = Path(work) / "decode"
        build(Path(sys.argv[1]), exe)
        sample = Path(work) / "tones.mkv"
        waves = "|".join(f"0.08*sin(2*PI*{hz}*t)" for hz in (440, 660, 880, 80, 330, 550))
        subprocess.run(
            [
                "ffmpeg",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                f"aevalsrc={waves}:s=48000:d=6:c=5.1",
                "-c:a",
                "truehd",
                "-strict",
                "-2",
                sample,
            ],
            check=True,
        )
        results = [
            subprocess.run([exe, path], check=False).returncode for path in [sample, *sys.argv[2:]]
        ]
        sys.exit(int(any(results)))
