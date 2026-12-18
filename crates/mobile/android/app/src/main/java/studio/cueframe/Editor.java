package studio.cueframe;

final class Editor {
    static { System.loadLibrary("cueframe"); }
    static native byte[] edit(byte[] request);
}
