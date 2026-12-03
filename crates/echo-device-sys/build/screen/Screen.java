// Loader for the vendored screen UI (third_party/hassmic/src/ui, libhmui.so), as
// echo-dot-assist's tools/mkscreen.py assembles it (MIT). The device role runs
//   CLASSPATH=<dir>/screen.dex app_process / Screen <dir>/libhmui.so
// JNI_OnLoad starts the UI thread; this thread waits for ever and the UI ends the process.
public class Screen {
    public static void main(String[] args) throws InterruptedException {
        System.load(args[0]);
        Thread.currentThread().join();
    }
}
