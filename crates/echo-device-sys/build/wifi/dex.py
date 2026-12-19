"""Build an embedded dex with the same installed tools as echo-screen.

Usage: dex.py OUT_DIR [JAVA_SOURCE]. The source defaults to EchoWifi.java.
"""

import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def main(out, source=None):
    sdk = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")
    if not sdk:
        raise SystemExit("embedded dex: set ANDROID_HOME to the installed Android SDK")
    sdk = Path(sdk)
    android = sdk / "platforms/android-34/android.jar"
    tools = sdk / "build-tools/35.0.0"
    d8 = [tools / "d8"]
    if not d8[0].is_file():
        d8 = ["java", "-cp", tools / "lib/d8.jar", "com.android.tools.r8.D8"]
    source = source or Path(__file__).with_name("EchoWifi.java")
    with TemporaryDirectory(prefix="echo-wifi-dex-") as work:
        subprocess.run(
            ["javac", "--release", "8", "-classpath", android, "-d", work, source],
            check=True,
        )
        # API 25, the oldest Echo (cronos, Android 7.1): d8 then writes dex 037,
        # which its runtime loads; API 28 would write dex 039, which it does not.
        subprocess.run(
            [*d8, "--min-api", "25", "--lib", android, "--output", out,
             *sorted(Path(work).glob("*.class"))],
            check=True,
        )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) > 2 else None)
