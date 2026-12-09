package dev.texzi.mobile;

import java.io.IOException;

final class Core {
    static { System.loadLibrary("texzi_mobile_document"); }
    static native String read(byte[] original) throws IOException;
    static native byte[] encodeEdit(byte[] original, String normalizedSource) throws IOException;
    private Core() {}
}
