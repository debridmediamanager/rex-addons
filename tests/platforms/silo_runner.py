import json
import os
import secrets
import subprocess
from pathlib import Path

from support import artifact, command

GO = "golang@sha256:648f440f42a0958804efb24df176f806f9d353b41f1c0627f666428e40310f6b"
PACKAGES = {
    "autoscan-arr": (
        "0.1.4",
        "8356a6d0a2aa5c0eeeff0329df55f152870775c9182e92d02d0634ad9bd8a15e",
    ),
    "metadata-ebook": (
        "0.1.5",
        "b78a864b7532882a47c19859652c748319bd00926bdc032d5a92d31d5bdac36e",
    ),
}


def docker(*args, timeout):
    name = "addon-lab-" + secrets.token_hex(6)
    try:
        return command(
            "docker",
            "run",
            "--name",
            name,
            "--rm",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--cpus=1.5",
            "--memory=2g",
            *args,
            timeout=timeout,
        )
    except (subprocess.TimeoutExpired, KeyboardInterrupt):
        # Killing the foreground Docker CLI may leave its container running.
        subprocess.run(["docker", "rm", "-f", name], timeout=30, check=False)
        raise


def prepare(root, cache):
    root.mkdir(exist_ok=True)
    build = cache / "go"
    build.mkdir(parents=True, exist_ok=True)
    source = Path(__file__).resolve().parent / "silo"
    docker(
        "-v",
        f"{source}:/src:ro",
        "-w",
        "/src",
        "-v",
        f"{build}:/cache",
        "-v",
        f"{root}:/out",
        "-e",
        "GOCACHE=/cache/build",
        "-e",
        "GOMODCACHE=/cache/mod",
        "-e",
        "GOTOOLCHAIN=local",
        GO,
        "sh",
        "-ec",
        "go build -mod=readonly -o /out/hello github.com/Silo-Server/silo-plugin-sdk/examples/hello-runtime-host && go build -mod=readonly -o /out/probe ./probe && go test -mod=readonly -c -o /out/tests .",
        timeout=600,
    )
    return {"sdk": "0.40.0"}


def install(root, cache, name):
    if name in PACKAGES:
        version, sha = PACKAGES[name]
        url = f"https://github.com/Silo-Server/silo-plugin-{name}/releases/download/v{version}/plugin-linux-amd64"
        binary = root / name
        verified = artifact(cache, url, sha)
        if binary.exists():
            if binary.read_bytes() != verified:
                raise AssertionError("Unexpected plugin executable")
        else:
            binary.write_bytes(verified)
        binary.chmod(0o500)
    else:
        version = "0.40.0"
    return version


def exercise(root, cache, name, test):
    version = install(root, cache, name)
    out = docker(
        "--network",
        "bridge" if name == "metadata-ebook" else "none",
        "--read-only",
        "--tmpfs",
        "/tmp",
        "-v",
        f"{root}:/plugins:ro",
        "-w",
        "/plugins",
        GO,
        "./tests",
        "-test.v",
        "-test.timeout=50s",
        "-test.run=^" + test + "$",
        timeout=75,
    )
    if "--- PASS: " + test + " " not in out:
        raise AssertionError("Go test did not run")
    (observation,) = [
        json.loads(line.removeprefix("OBSERVED "))
        for line in out.splitlines()
        if line.startswith("OBSERVED ")
    ]
    return {"package": name, "version": version, "test": test, "observed": observation}
