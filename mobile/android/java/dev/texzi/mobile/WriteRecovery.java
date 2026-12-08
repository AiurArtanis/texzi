package dev.texzi.mobile;

import android.content.Context;
import android.net.Uri;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.util.AtomicFile;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.DigestInputStream;
import java.security.DigestOutputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Arrays;
import java.util.TreeSet;

/** Private, checksummed byte pairs. A provider can truncate an existing document before write fails. */
final class WriteRecovery {
    private static final int FORMAT = 0x545A5201;
    private static final String EXT = ".record";
    private final Context context;
    private final File directory;

    static final class Entry {
        final String key, uri, name, originalCopy, draftCopy;
        final byte[] original, draft;

        Entry(String key, String uri, String name, byte[] original, byte[] draft, String originalCopy, String draftCopy) {
            this.key = key;
            this.uri = uri;
            this.name = name;
            this.original = original;
            this.draft = draft;
            this.originalCopy = originalCopy;
            this.draftCopy = draftCopy;
        }
    }

    WriteRecovery(Context context) {
        this.context = context.getApplicationContext();
        directory = new File(this.context.getNoBackupFilesDir(), "pending-document-writes");
    }

    private static MessageDigest sha256() {
        try { return MessageDigest.getInstance("SHA-256"); }
        catch (NoSuchAlgorithmException e) { throw new AssertionError(e); }
    }
    private String key(Uri uri) {
        byte[] hash = sha256().digest(Original.documentKey(context, uri).getBytes(StandardCharsets.UTF_8));
        StringBuilder text = new StringBuilder(64);
        for (byte b : hash) text.append(Character.forDigit((b & 255) >>> 4, 16)).append(Character.forDigit(b & 15, 16));
        return text.toString();
    }
    private AtomicFile file(String key) throws IOException {
        if (key == null || !key.matches("[a-f0-9]{64}")) throw new IOException("写入保全标识无效。");
        return new AtomicFile(new File(directory, key + EXT));
    }
    private void syncDirectory(File dir) throws IOException {
        try {
            FileDescriptor fd = Os.open(dir.getPath(), OsConstants.O_RDONLY, 0);
            try { Os.fsync(fd); } finally { Os.close(fd); }
        } catch (ErrnoException e) { throw new IOException("无法确认写入保全已落盘。", e); }
    }
    private static byte[] bytes(DataInputStream in) throws IOException {
        int size = in.readInt();
        if (size < 0 || size > Original.MAX_BYTES) throw new IOException("写入保全的长度异常。");
        byte[] value = new byte[size];
        in.readFully(value);
        return value;
    }
    private static void putBytes(DataOutputStream out, byte[] data) throws IOException {
        if (data.length > Original.MAX_BYTES) throw new IOException("超过移动文档大小限制。");
        out.writeInt(data.length);
        out.write(data);
    }
    Entry load(String key) throws IOException {
        synchronized (WriteRecovery.class) {
            AtomicFile f = file(key);
            try (FileInputStream raw = f.openRead()) {
                MessageDigest digest = sha256();
                DigestInputStream checked = new DigestInputStream(raw, digest);
                DataInputStream in = new DataInputStream(checked);
                if (in.readInt() != FORMAT) throw new IOException("写入保全格式无效。");
                Entry e = new Entry(key, in.readUTF(), in.readUTF(), bytes(in), bytes(in), in.readUTF(), in.readUTF());
                checked.on(false);
                byte[] expected = new byte[32];
                in.readFully(expected);
                if (!MessageDigest.isEqual(expected, digest.digest()) || in.read() != -1 || !key(Uri.parse(e.uri)).equals(key)) {
                    throw new IOException("写入保全校验失败。");
                }
                return e;
            }
        }
    }
    private void store(Entry entry) throws IOException {
        if (!directory.isDirectory()) {
            if (!directory.mkdir() && !directory.isDirectory()) throw new IOException("无法建立本地写入保全。");
            syncDirectory(directory.getParentFile());
        }
        AtomicFile f = file(entry.key);
        FileOutputStream raw = f.startWrite();
        try {
            MessageDigest digest = sha256();
            DigestOutputStream checked = new DigestOutputStream(raw, digest);
            DataOutputStream out = new DataOutputStream(checked);
            out.writeInt(FORMAT);
            out.writeUTF(entry.uri);
            out.writeUTF(entry.name);
            putBytes(out, entry.original);
            putBytes(out, entry.draft);
            out.writeUTF(entry.originalCopy);
            out.writeUTF(entry.draftCopy);
            checked.on(false);
            out.write(digest.digest());
            out.flush();
            raw.getFD().sync();
        } catch (IOException | RuntimeException e) {
            f.failWrite(raw);
            throw e;
        }
        f.finishWrite(raw);
        syncDirectory(directory);
        Entry stored = load(entry.key);
        if (!entry.uri.equals(stored.uri) || !entry.name.equals(stored.name)
            || !Arrays.equals(entry.original, stored.original) || !Arrays.equals(entry.draft, stored.draft)
            || !entry.originalCopy.equals(stored.originalCopy) || !entry.draftCopy.equals(stored.draftCopy)) {
            throw new IOException("写入保全回读不符。");
        }
    }
    String begin(Original doc, byte[] draft) throws IOException {
        synchronized (WriteRecovery.class) {
            String key = key(doc.uri);
            File path = file(key).getBaseFile();
            if (path.exists() || new File(path + ".bak").exists()) {
                throw new IOException("该原件有待处理的写入保全，请先导出两份文件。");
            }
            store(new Entry(key, doc.uri.toString(), doc.name, doc.bytes(), draft, "", ""));
            return key;
        }
    }
    void finish(String key) throws IOException {
        synchronized (WriteRecovery.class) {
            AtomicFile f = file(key);
            f.delete();
            if (f.getBaseFile().exists() || new File(f.getBaseFile()+".bak").exists()) throw new IOException("保全记录暂未清退。");
            syncDirectory(directory);
        }
    }
    Entry first() throws IOException {
        synchronized (WriteRecovery.class) {
            if (!directory.exists()) return null;
            String[] files = directory.list();
            if (files == null) throw new IOException("无法读取本地写入保全。");
            TreeSet<String> keys = new TreeSet<>();
            for (String name : files) {
                if (name.matches("[a-f0-9]{64}\\.record(\\.bak)?")) keys.add(name.substring(0,64));
            }
            return keys.isEmpty() ? null : load(keys.first());
        }
    }
    void export(String key, boolean draft, Original target) throws IOException {
        synchronized (WriteRecovery.class) {
            Entry e = load(key);
            String found = target.uri.toString();
            for (String previous : new String[]{e.uri, e.originalCopy, e.draftCopy}) {
                if (!previous.isEmpty() && Original.sameDocument(context, Uri.parse(previous), target.uri)) {
                    throw new IOException("请选择独立的新文件，保留原件与已导出的副本。");
                }
            }
            if (!(draft ? e.draftCopy : e.originalCopy).isEmpty()) throw new IOException("这份内容已导出。");
            target.writeVerified(context, draft ? e.draft : e.original, null);
            if (!(draft ? e.originalCopy : e.draftCopy).isEmpty()) {
                finish(key);
            } else {
                store(new Entry(key,e.uri,e.name,e.original,e.draft,draft ? e.originalCopy : found,draft ? found : e.draftCopy));
            }
        }
    }
}
