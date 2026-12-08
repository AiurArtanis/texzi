package dev.texzi.mobile;

import java.io.IOException;

final class Core {
    static { System.loadLibrary("texzi_mobile_document"); }
    static native String open(byte[] original) throws IOException;
    static native byte[] encode(String normalizedSource) throws IOException;
    private Core() {}
}
