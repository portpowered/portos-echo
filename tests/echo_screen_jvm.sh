#!/bin/sh
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
if [ -n "${JAVA_HOME_17_X64:-}" ]; then
  PATH="$JAVA_HOME_17_X64/bin:$PATH"
  export PATH
fi
out="$root/target/echo-screen/host-tests"
mkdir -p "$out"
src="$root/apps/echo-screen/src/org/portos/echoscreen"
javac --release 8 -d "$out" "$src/Secret.java" "$src/RetryPolicy.java" \
  "$src/ScreenConfig.java" "$src/ScreenLoad.java" "$src/CameraPairing.java" "$src/CameraWire.java" \
  "$src/CameraChoice.java" "$src/CameraDescription.java" "$src/StillCapture.java" "$src/AvcStream.java" "$src/VideoUplink.java" \
  "$src/StreamCapture.java" "$src/NativeCameraClient.java" "$src/NavigationGuard.java" \
  "$root/tests/echo-screen/ScreenTest.java" "$root/tests/echo-screen/NavigationGuardTest.java" \
  "$root/tests/echo-screen/CameraTest.java" "$root/tests/echo-screen/StillCaptureTest.java" \
  "$root/tests/echo-screen/StreamCaptureTest.java" "$root/tests/echo-screen/CameraChoiceTest.java" \
  "$root/tests/echo-screen/AvcStreamTest.java" "$root/tests/echo-screen/NativeCameraVideoTest.java"
java -cp "$out" org.portos.echoscreen.ScreenTest
java -cp "$out" org.portos.echoscreen.NavigationGuardTest
java -cp "$out" org.portos.echoscreen.CameraTest "$root/tests/echo-screen/camera-vectors.tsv"
java -cp "$out" org.portos.echoscreen.StillCaptureTest
java -cp "$out" org.portos.echoscreen.StreamCaptureTest
java -cp "$out" org.portos.echoscreen.CameraChoiceTest
java -cp "$out" org.portos.echoscreen.AvcStreamTest
java -cp "$out" org.portos.echoscreen.NativeCameraVideoTest
