package com.tether.guestagent;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Reads and writes the Android system clipboard on the main Looper thread.
 */
public final class ClipboardHelper {
    private final Context context;
    private final Handler mainHandler;

    public ClipboardHelper(Context context) {
        this.context = context;
        this.mainHandler = new Handler(Looper.getMainLooper());
    }

    public String getText() {
        AtomicReference<String> result = new AtomicReference<>("");
        CountDownLatch latch = new CountDownLatch(1);
        mainHandler.post(() -> {
            try {
                ClipboardManager cm = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null && cm.hasPrimaryClip()) {
                    ClipData clip = cm.getPrimaryClip();
                    if (clip != null && clip.getItemCount() > 0) {
                        CharSequence seq = clip.getItemAt(0).coerceToText(context);
                        if (seq != null) {
                            result.set(seq.toString());
                        }
                    }
                }
            } catch (Throwable t) {
                System.err.println("[tether-guest-agent] CLIPBOARD_GET failed: " + t.getMessage());
            } finally {
                latch.countDown();
            }
        });
        try {
            latch.await(2, TimeUnit.SECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return result.get();
    }

    public boolean setText(String text) {
        AtomicReference<Boolean> ok = new AtomicReference<>(false);
        CountDownLatch latch = new CountDownLatch(1);
        mainHandler.post(() -> {
            try {
                ClipboardManager cm = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("tether", text == null ? "" : text));
                    ok.set(true);
                }
            } catch (Throwable t) {
                System.err.println("[tether-guest-agent] CLIPBOARD_SET failed: " + t.getMessage());
            } finally {
                latch.countDown();
            }
        });
        try {
            latch.await(2, TimeUnit.SECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return ok.get();
    }
}
