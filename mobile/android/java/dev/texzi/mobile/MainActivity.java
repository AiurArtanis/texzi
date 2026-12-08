package dev.texzi.mobile;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.net.Uri;
import android.graphics.Rect;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.view.WindowInsets;
import com.longbridge.nsh.NshHostReply;
import com.longbridge.nsh.NshView;
import java.io.IOException;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    private static final int OPEN = 40, CREATE = 41, COPY = 42, EXPORT_ORIGINAL = 43, EXPORT_DRAFT = 44;
    private NshView editor;
    private final ExecutorService io = Executors.newSingleThreadExecutor();
    private Original current;
    private WriteRecovery recovery;
    private NshHostReply picker;
    private String copyText;
    private String recoveryKey;
    private boolean dirty;
    private boolean imeVisible;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        recovery = new WriteRecovery(this);
        editor = new NshView(this);
        setContentView(editor);
        editor.setErrorListener(message -> Log.e("TexziMobile", message));
        // adjustResize can remove the IME from the embedded surface's overlap
        // entirely. Its window still reports the keyboard's true visibility.
        editor.getViewTreeObserver().addOnGlobalLayoutListener(this::reportIme);
        editor.handle("dirty", (value, reply) -> dirty = Boolean.TRUE.equals(value));
        editor.handle("open", (data, reply) -> choose(OPEN, reply, null));
        editor.handle("create", (data, reply) -> choose(CREATE, reply, null));
        editor.handle("saveAs", (data, reply) -> choose(COPY, reply, text(data)));
        editor.handle("pendingWrite", (data, reply) -> io.execute(() -> {
            try {
                WriteRecovery.Entry entry = recovery.first();
                if (entry == null) { reply.resolve(null); return; }
                Map<String,Object> info = new HashMap<>();
                info.put("key",entry.key); info.put("name",entry.name);
                info.put("originalDone",!entry.originalCopy.isEmpty()); info.put("draftDone",!entry.draftCopy.isEmpty());
                reply.resolve(info);
            } catch (Exception e) { reply.reject(detail(e)); }
        }));
        editor.handle("exportOriginal", (data, reply) -> export(EXPORT_ORIGINAL, data, reply));
        editor.handle("exportDraft", (data, reply) -> export(EXPORT_DRAFT, data, reply));
        editor.handle("save", (data, reply) -> {
            String source = text(data);
            Original target = current;
            if (source == null || target == null) { reply.reject("尚未打开文档。"); return; }
            io.execute(() -> {
                try {
                    String verified;
                    synchronized (WriteRecovery.class) { verified = target.writeVerified(this, Core.encode(source), recovery); }
                    reply.resolve(state(target, source, "已写回原件 · " + verified));
                } catch (Exception e) {
                    if (e instanceof SecurityException) {
                        runOnUiThread(() -> editor.send("writeLost", true));
                        reply.reject("已失去原件写权限，编辑仍保留。请另存为新文件。");
                    } else if (e instanceof Original.Unconfirmed) {
                        runOnUiThread(() -> editor.send("writeIncomplete", true));
                        reply.reject(detail(e));
                    } else reply.reject("原件保存未确认。" + detail(e));
                }
            });
        });
        editor.loadAssetBundle("nsh");
    }
    private void reportIme() {
        WindowInsets insets = editor.getRootWindowInsets();
        boolean visible;
        if (Build.VERSION.SDK_INT >= 30 && insets != null) {
            visible = insets.isVisible(WindowInsets.Type.ime());
        } else {
            Rect shown = new Rect();
            editor.getWindowVisibleDisplayFrame(shown);
            visible = editor.getRootView().getHeight() - shown.bottom
                    > 100 * getResources().getDisplayMetrics().density;
        }
        if (visible != imeVisible) { imeVisible = visible; editor.send("imeVisible", visible); }
    }
    private static String text(Object value) {
        if (!(value instanceof Map)) return null;
        Object text = ((Map<?,?>)value).get("text");
        return text instanceof String ? (String)text : null;
    }
    private static String detail(Exception e) { return e.getMessage() == null ? e.getClass().getSimpleName() : e.getMessage(); }
    private static boolean isExport(int kind) { return kind == EXPORT_ORIGINAL || kind == EXPORT_DRAFT; }
    private void export(int kind, Object value, NshHostReply reply) {
        if (!(value instanceof Map) || !(((Map<?,?>)value).get("key") instanceof String)) {
            reply.reject("未选中写入保全。"); return;
        }
        String key = (String)((Map<?,?>)value).get("key");
        io.execute(() -> {
            try {
                WriteRecovery.Entry e = recovery.load(key);
                runOnUiThread(() -> {
                    if (picker != null) { reply.reject("系统文件入口正在使用。"); return; }
                    recoveryKey = key;
                    choose(kind,reply,(kind == EXPORT_DRAFT ? "编辑草稿-" : "写入前原件-") + e.name);
                });
            } catch (Exception e) { reply.reject(detail(e)); }
        });
    }
    private void choose(int kind, NshHostReply reply, String text) {
        if (picker != null) { reply.reject("系统文件入口正在使用。"); return; }
        if (kind == COPY && text == null) { reply.reject("缺少待保存正文。"); return; }
        Runnable next = () -> {
            Intent i = new Intent(kind == OPEN ? Intent.ACTION_OPEN_DOCUMENT : Intent.ACTION_CREATE_DOCUMENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            i.setType(kind == OPEN ? "*/*" : "text/markdown");
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION |
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
            if (isExport(kind)) i.putExtra(Intent.EXTRA_TITLE, text);
            else if (kind != OPEN) i.putExtra(Intent.EXTRA_TITLE, kind == COPY && current != null ? "副本-" + current.name : "未命名.md");
            picker = reply; copyText = text;
            try { startActivityForResult(i, kind); }
            catch (RuntimeException e) { picker = null; copyText = null; reply.reject(detail(e)); }
        };
        if (dirty && (kind == OPEN || kind == CREATE)) {
            new AlertDialog.Builder(this).setMessage("放弃当前未保存的编辑并选择其他文档？")
                .setPositiveButton("放弃并继续", (d,b) -> next.run())
                .setNegativeButton("继续编辑", (d,b) -> reply.resolve(null))
                .setOnCancelListener(d -> reply.resolve(null)).show();
        } else next.run();
    }
    @Override protected void onActivityResult(int request, int code, Intent data) {
        super.onActivityResult(request, code, data);
        if (request < OPEN || request > EXPORT_DRAFT || picker == null) return;
        NshHostReply reply = picker; picker = null;
        String source = copyText; copyText = null;
        String pending = recoveryKey; recoveryKey = null;
        if (code != RESULT_OK || data == null) { reply.resolve(null); return; }
        Uri uri = data.getData(); int flags = data.getFlags();
        io.execute(() -> {
            try {
                Original target = Original.open(this, uri, flags);
                if (request != OPEN && target.bytes().length != 0) throw new IOException("所选位置已有内容，请另选新文件。");
                if (isExport(request)) {
                    recovery.export(pending, request == EXPORT_DRAFT, target);
                    reply.resolve("副本已另存并逐字节回读。");
                    return;
                }
                if (request == COPY) {
                    if (current != null && current.sameDocument(this, target)) throw new IOException("请选择不同于原件的新文件。");
                    target.writeVerified(this, Core.encode(source), null);
                }
                String content = request == COPY ? source : Core.open(target.bytes());
                Map<String,Object> result = state(target, content, request == COPY ? "已保存所选副本，并已逐字节回读。" : "");
                runOnUiThread(() -> { current = target; reply.resolve(result); });
            } catch (Exception e) { reply.reject(detail(e)); }
        });
    }
    private Map<String,Object> state(Original target, String text, String message) {
        Map<String,Object> out = new HashMap<>();
        out.put("text",text); out.put("name",target.name); out.put("writable",target.writable(this)); out.put("message",message);
        return out;
    }
    @Override public void onBackPressed() {
        if (!dirty) { super.onBackPressed(); return; }
        new AlertDialog.Builder(this).setMessage("当前文档有未保存的编辑。")
            .setNegativeButton("继续编辑",null).setPositiveButton("放弃并退出",(d,b) -> finish()).show();
    }
    @Override protected void onDestroy() {
        io.shutdown(); editor.destroy(); super.onDestroy();
    }
}
