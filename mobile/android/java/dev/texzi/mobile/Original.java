package dev.texzi.mobile;

import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.net.Uri;
import android.os.Process;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.Arrays;

/** The picker URI, last verified bytes and the grant returned by the same result. */
final class Original {
    static final class Unconfirmed extends IOException {
        Unconfirmed(Exception cause) {
            super("原件可能已部分写入。写入前原件和编辑草稿均已保全，可分别另存。" +
                  (cause.getMessage() == null ? "" : cause.getMessage()), cause);
        }
    }
    static final int MAX_BYTES = 1024 * 1024;
    final Uri uri;
    final String name;
    final boolean grantedWrite;
    private byte[] baseline;

    private Original(Uri uri, String name, boolean grantedWrite, byte[] baseline) {
        this.uri = uri;
        this.name = name;
        this.grantedWrite = grantedWrite;
        this.baseline = baseline;
    }
    static Original open(Context context, Uri uri, int grant) throws IOException {
        if (uri == null || !"content".equals(uri.getScheme())) throw new IOException("请选择系统文档。");
        ContentResolver resolver = context.getContentResolver();
        int modes = grant & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
        if ((grant & Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION) != 0) {
            try { resolver.takePersistableUriPermission(uri, modes); }
            catch (SecurityException ignored) { /* A session-only provider can still grant live access. */ }
        }
        String name = null;
        try (Cursor c = resolver.query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) name = c.getString(0);
        }
        if (name == null) name = "文档";
        return new Original(uri, name, (modes & Intent.FLAG_GRANT_WRITE_URI_PERMISSION) != 0, read(resolver, uri));
    }
    byte[] bytes() { return baseline.clone(); }
    private static boolean bom(byte[] b) {
        return b.length >= 3 && (b[0] & 255) == 239 && (b[1] & 255) == 187 && (b[2] & 255) == 191;
    }
    private static boolean crlfOnly(byte[] b) {
        boolean found = false;
        for (int i = 0; i < b.length; i++) {
            if (b[i] == 10) return false;
            if (b[i] == 13) {
                if (++i >= b.length || b[i] != 10) return false;
                found = true;
            }
        }
        return found;
    }
    private static boolean hasAmpEntity(byte[] b) {
        for (int i = 0; i + 4 < b.length; i++) {
            if (b[i] == '&' && b[i+1] == 'a' && b[i+2] == 'm' && b[i+3] == 'p' && b[i+4] == ';') return true;
        }
        return false;
    }
    boolean writable(Context c) {
        if (!grantedWrite || c.checkUriPermission(uri, Process.myPid(), Process.myUid(),
                Intent.FLAG_GRANT_WRITE_URI_PERMISSION) != PackageManager.PERMISSION_GRANTED) return false;
        if (!DocumentsContract.isDocumentUri(c, uri)) return true;
        try (Cursor flags = c.getContentResolver().query(uri, new String[]{DocumentsContract.Document.COLUMN_FLAGS}, null, null, null)) {
            return flags != null && flags.moveToFirst()
                && (flags.getLong(0) & DocumentsContract.Document.FLAG_SUPPORTS_WRITE) != 0;
        } catch (SecurityException e) { return false; }
    }
    boolean sameDocument(Context c, Original other) {
        return sameDocument(c, uri, other.uri);
    }
    static String documentKey(Context c, Uri uri) {
        if (!DocumentsContract.isDocumentUri(c, uri)) return uri.toString();
        return DocumentsContract.buildDocumentUri(uri.getAuthority(), DocumentsContract.getDocumentId(uri)).toString();
    }
    static boolean sameDocument(Context c, Uri first, Uri second) {
        return first.equals(second) || documentKey(c, first).equals(documentKey(c, second));
    }
    String writeVerified(Context c, byte[] bytes, WriteRecovery recovery) throws IOException {
        if (!writable(c)) throw new SecurityException("已失去原件写权限，请另存为副本。");
        ContentResolver resolver = c.getContentResolver();
        if (!Arrays.equals(read(resolver, uri), baseline)) throw new IOException("原件已被其他应用修改，请另存为副本。");
        String cleanup = "";
        if (!Arrays.equals(bytes, baseline)) {
            if (recovery == null && baseline.length != 0) throw new IOException("请选择一个新的空文件。");
            String key = recovery == null ? null : recovery.begin(this, bytes);
            if (key != null && !Arrays.equals(read(resolver, uri), baseline)) {
                throw new IOException("原件在写入前已变化，已停止。可导出写入前原件和编辑草稿。");
            }
            try {
                try (OutputStream out = resolver.openOutputStream(uri, "rwt")) {
                    if (out == null) throw new IOException("提供者未打开写入流。");
                    out.write(bytes);
                    out.flush();
                }
                if (!Arrays.equals(read(resolver, uri), bytes)) throw new IOException("提供者写后回读不符。");
            } catch (IOException | RuntimeException e) {
                if (key == null) throw e;
                throw new Unconfirmed(e);
            }
            if (key != null) {
                try { recovery.finish(key); }
                catch (IOException e) { cleanup = "。本地保全待处理"; }
            }
        }
        java.util.ArrayList<String> kept = new java.util.ArrayList<>();
        if (bom(baseline) && bom(bytes)) kept.add("UTF-8 BOM");
        if (crlfOnly(baseline) && crlfOnly(bytes)) kept.add("CRLF");
        if (hasAmpEntity(baseline) && hasAmpEntity(bytes)) kept.add("&amp;");
        baseline = bytes.clone();
        return (kept.isEmpty() ? "已逐字节回读" : "逐字节回读，保留 " + android.text.TextUtils.join(" / ", kept)) + cleanup;
    }
    private static byte[] read(ContentResolver r, Uri uri) throws IOException {
        try (InputStream in = r.openInputStream(uri); ByteArrayOutputStream memory = new ByteArrayOutputStream()) {
            if (in == null) throw new IOException("无法读取系统文档。");
            byte[] buffer = new byte[16 * 1024];
            for (int n; (n = in.read(buffer)) >= 0;) {
                if (memory.size() + n > MAX_BYTES) throw new IOException("本移动原型支持最多 1 MiB 的文档。");
                memory.write(buffer, 0, n);
            }
            return memory.toByteArray();
        }
    }
}
