"""FFmpeg-only tests. No running rex instance or checkout is needed."""

import json
import subprocess
import tempfile
from pathlib import Path

import rex_edits


def ffmpeg(*args):
    return subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", *args])


def samples(path, ordinal):
    return ffmpeg(
        "-i", path, "-map", f"0:a:{ordinal}", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"
    )


def gap_check():
    """Replay the initial TrueHD packet timestamps from two Kodi Wiki samples."""
    from clean import mute_filter

    # ffprobe -select_streams a:0 -read_intervals "%+#6" -show_frames
    # -show_entries frame=pts_time,nb_samples -of json on Samples 12 and 14.
    for sample in ("TPJn0CxT", "2ew0DApT"):
        frames = json.loads((rex_edits.HERE / "fixtures" / f"{sample}.json").read_text())["frames"]
        step = frames[0]["nb_samples"]
        assert all(frame["nb_samples"] == step for frame in frames)
        starts = [round(float(frame["pts_time"]) * 48000) for frame in frames]
        pts = f"N+{starts[-1] - (len(frames) - 1) * step}"
        for index, start in reversed(list(enumerate(starts))):
            pts = f"if(eq(N,{index * step}),{start},{pts})"
        # Each frame carries an audible tone. Continue the recorded clock for
        # enough frames to straddle several 96 ms FLAC packets.
        src = f"sine=frequency=770:sample_rate=48000:duration=0.4,asetnsamples=n={step},asetpts='{pts}'"
        with tempfile.TemporaryDirectory() as work:
            output = Path(work) / "out.mkv"
            ffmpeg(
                "-f",
                "lavfi",
                "-i",
                src,
                "-af",
                mute_filter([(180, 230, "mute")]),
                "-c:a",
                "flac",
                output,
            )
            raw = samples(output, 0)
            assert any(raw[: step * 2])
            assert not any(raw[step * 2 : (starts[1] - 96) * 2]), (
                sample,
                "sound moved into timestamp gap",
            )
            pcm = memoryview(raw).cast("h")
            resumed = next(i for i in range(step, len(pcm)) if pcm[i])
            assert abs(resumed - starts[1]) <= 1, (sample, resumed, starts[1])
            assert any(raw[110 * 96 : 175 * 96]) and not any(raw[182 * 96 : 228 * 96])
            assert any(raw[232 * 96 : 300 * 96])
            print(sample, "initial gap, following tone and mute verified")


def dense_sheet():
    """Exercise all 2,048 edits with alternating muted and audible milliseconds."""
    from clean import mute_filter

    intervals = [(i * 2, i * 2 + 1, "mute") for i in range(2048)]
    raw = ffmpeg(
        "-f",
        "lavfi",
        "-i",
        "aevalsrc=0.25:s=48000:d=4.096",
        "-af",
        mute_filter(intervals),
        "-f",
        "s16le",
        "-",
    )
    assert len(raw) == 4096 * 96
    for i in range(4096):
        assert any(raw[i * 96 + 4 : (i + 1) * 96 - 4]) == bool(i % 2), i
    print("dense sheet: all 2048 mute intervals and gaps verified")


if __name__ == "__main__":
    dense_sheet()
    gap_check()
