package com.tether.guestagent;

import android.app.ActivityOptions;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Display;

import java.nio.ByteBuffer;

/**
 * Owns a single VirtualDisplay + ImageReader(RGBA_8888) for a launched Android package
 * and streams captured frames to {@link FrameStreamer}.
 */
public final class DisplaySession {
    // Hidden DisplayManager flags for trusted/launchable virtual displays when running as root/shell
    private static final int VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH = 1 << 6;
    private static final int VIRTUAL_DISPLAY_FLAG_SHOULD_SHOW_SYSTEM_DECORATIONS = 1 << 9;
    private static final int VIRTUAL_DISPLAY_FLAG_TRUSTED = 1 << 10;

    private final int hostDisplayId;
    private final String packageName;
    private final Context context;
    private final DisplayManager displayManager;
    private final FrameStreamer streamer;
    private final HandlerThread handlerThread;
    private final Handler handler;

    private final Object lock = new Object();
    private int width;
    private int height;
    private int dpi;
    private ImageReader imageReader;
    private GlSurfaceCapture glCapture;
    private VirtualDisplay virtualDisplay;
    private int androidDisplayId = Display.INVALID_DISPLAY;
    private byte[] reusableRgbaBuffer;
    private boolean firstFrameLogged = false;
    private volatile boolean closed = false;
    private String resolvedComponent = null;
    private long lastImageReaderFrameNs = 0;
    private volatile long minFrameIntervalNs = 16_666_666L;

    public void setMaxFps(int fps) {
        this.minFrameIntervalNs = (fps <= 0) ? 0L : (1_000_000_000L / fps);
        GlSurfaceCapture cap = this.glCapture;
        if (cap != null) {
            cap.setMaxFps(fps);
        }
    }

    public DisplaySession(
            int hostDisplayId,
            String packageName,
            int width,
            int height,
            int dpi,
            Context context,
            DisplayManager displayManager,
            FrameStreamer streamer) {
        this.hostDisplayId = hostDisplayId;
        this.packageName = packageName;
        this.width = Math.max(64, width);
        this.height = Math.max(64, height);
        this.dpi = Math.max(160, dpi);
        this.context = context;
        this.displayManager = displayManager;
        this.streamer = streamer;

        this.handlerThread = new HandlerThread("tether-vd-" + hostDisplayId);
        this.handlerThread.start();
        this.handler = new Handler(this.handlerThread.getLooper());

        createVirtualDisplay();
    }

    private void createVirtualDisplay() {
        synchronized (lock) {
            this.imageReader = createReader(width, height);
            int baseFlags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC
                    | DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY;
            int[] flagCandidates = new int[]{
                    baseFlags | VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH
                            | VIRTUAL_DISPLAY_FLAG_TRUSTED,
                    baseFlags | VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH,
                    baseFlags
            };

            SecurityException lastSec = null;
            for (int flags : flagCandidates) {
                try {
                    this.virtualDisplay = displayManager.createVirtualDisplay(
                            "tether-" + hostDisplayId + "-" + packageName,
                            width,
                            height,
                            dpi,
                            imageReader.getSurface(),
                            flags,
                            null,
                            handler);
                    break;
                } catch (SecurityException se) {
                    lastSec = se;
                }
            }
            if (this.virtualDisplay == null && lastSec != null) {
                throw lastSec;
            }

            if (virtualDisplay != null && virtualDisplay.getDisplay() != null) {
                this.androidDisplayId = virtualDisplay.getDisplay().getDisplayId();
            }
            System.out.println("[tether-guest-agent] Created VirtualDisplay hostId=" + hostDisplayId
                    + " androidId=" + androidDisplayId + " " + width + "x" + height + "@" + dpi);
        }
    }

    private ImageReader createReader(int w, int h) {
        ImageReader reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2);
        reader.setOnImageAvailableListener(this::onImageAvailable, handler);
        return reader;
    }

    private void switchToGlCapture() {
        synchronized (lock) {
            if (closed || virtualDisplay == null || glCapture != null) {
                return;
            }
            ImageReader oldReader = this.imageReader;
            this.imageReader = null;
            if (oldReader != null) {
                oldReader.close();
            }
            GlSurfaceCapture capture = new GlSurfaceCapture(this.width, this.height, handler, (w, h, rgba) -> {
                if (closed) {
                    return;
                }
                streamer.sendFrame(hostDisplayId, w, h, rgba);
                if (!firstFrameLogged) {
                    firstFrameLogged = true;
                    System.out.println("[tether-guest-agent] First frame sent (GL) hostId=" + hostDisplayId
                            + " " + w + "x" + h + " bytes=" + rgba.length);
                }
            });
            this.glCapture = capture;
            long interval = this.minFrameIntervalNs;
            capture.setMaxFps(interval <= 0 ? 0 : (int) Math.max(1, 1_000_000_000L / interval));
            android.view.Surface glSurface = capture.initBlocking();
            virtualDisplay.setSurface(glSurface);
            System.out.println("[tether-guest-agent] Switched VirtualDisplay hostId=" + hostDisplayId
                    + " to GlSurfaceCapture (SurfaceTexture + EGL/GLES)");
        }
    }

    private void onImageAvailable(ImageReader reader) {
        if (closed) {
            return;
        }
        Image image = null;
        try {
            image = reader.acquireLatestImage();
            if (image == null) {
                return;
            }
            long nowNs = System.nanoTime();
            long interval = minFrameIntervalNs;
            if (interval > 0 && lastImageReaderFrameNs != 0 && (nowNs - lastImageReaderFrameNs) < interval) {
                return;
            }
            lastImageReaderFrameNs = nowNs;
            Image.Plane[] planes = image.getPlanes();
            if (planes == null || planes.length == 0) {
                return;
            }
            int imgW = image.getWidth();
            int imgH = image.getHeight();
            Image.Plane plane = planes[0];
            ByteBuffer buffer = plane.getBuffer();
            int pixelStride = plane.getPixelStride();
            int rowStride = plane.getRowStride();
            int expectedBytes = imgW * imgH * 4;

            if (reusableRgbaBuffer == null || reusableRgbaBuffer.length != expectedBytes) {
                reusableRgbaBuffer = new byte[expectedBytes];
            }

            if (pixelStride == 4 && rowStride == imgW * 4) {
                buffer.get(reusableRgbaBuffer, 0, expectedBytes);
            } else {
                int rowBytes = imgW * 4;
                byte[] rowScratch = new byte[rowStride];
                for (int row = 0; row < imgH; row++) {
                    int remaining = buffer.remaining();
                    int toRead = Math.min(rowStride, remaining);
                    buffer.get(rowScratch, 0, toRead);
                    if (pixelStride == 4) {
                        System.arraycopy(rowScratch, 0, reusableRgbaBuffer, row * rowBytes, rowBytes);
                    } else {
                        for (int col = 0; col < imgW; col++) {
                            int srcOff = col * pixelStride;
                            int dstOff = (row * imgW + col) * 4;
                            reusableRgbaBuffer[dstOff] = rowScratch[srcOff];
                            reusableRgbaBuffer[dstOff + 1] = rowScratch[srcOff + 1];
                            reusableRgbaBuffer[dstOff + 2] = rowScratch[srcOff + 2];
                            reusableRgbaBuffer[dstOff + 3] = rowScratch[srcOff + 3];
                        }
                    }
                }
            }
            streamer.sendFrame(hostDisplayId, imgW, imgH, reusableRgbaBuffer);
            if (!firstFrameLogged) {
                firstFrameLogged = true;
                System.out.println("[tether-guest-agent] First frame sent hostId=" + hostDisplayId
                        + " " + imgW + "x" + imgH + " bytes=" + expectedBytes);
            }
        } catch (Throwable t) {
            if (!closed) {
                String msg = t.getMessage();
                if (msg != null && msg.contains("producer output buffer format")) {
                    switchToGlCapture();
                    return;
                }
                System.err.println("[tether-guest-agent] Frame capture error: " + msg);
            }
        } finally {
            if (image != null) {
                image.close();
            }
        }
    }

    public boolean launchApp() {
        if (androidDisplayId == Display.INVALID_DISPLAY) {
            System.err.println("[tether-guest-agent] Cannot launch " + packageName + ": invalid displayId");
            return false;
        }
        // Clear any stale task on Display #0 so multi-activity splash -> main transitions stay on this VirtualDisplay.
        try {
            Runtime.getRuntime().exec(new String[]{"am", "force-stop", packageName}).waitFor();
        } catch (Throwable ignored) {
        }
        String resolvedComponent = null;
        try {
            PackageManager pm = context.getPackageManager();
            Intent launchIntent = pm.getLaunchIntentForPackage(packageName);
            if (launchIntent != null) {
                if (launchIntent.getComponent() != null) {
                    resolvedComponent = launchIntent.getComponent().flattenToShortString();
                    this.resolvedComponent = resolvedComponent;
                }
                launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK);
                ActivityOptions options = ActivityOptions.makeBasic();
                options.setLaunchDisplayId(androidDisplayId);
                Bundle optsBundle = options.toBundle();
                context.startActivity(launchIntent, optsBundle);
                System.out.println("[tether-guest-agent] Launched " + packageName
                        + " via ActivityOptions.setLaunchDisplayId(" + androidDisplayId + ")");
                scheduleDisplay0FallbackCheck();
                return true;
            }
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] startActivity failed, falling back to am start: " + t.getMessage());
        }

        // Fallback to `am start --display <id>` with resolved component or MAIN/LAUNCHER
        try {
            String cmd = (resolvedComponent != null)
                    ? "am start --display " + androidDisplayId + " -n " + resolvedComponent
                    : "am start --display " + androidDisplayId + " -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -p " + packageName;
            Process proc = Runtime.getRuntime().exec(new String[]{"sh", "-c", cmd});
            int rc = proc.waitFor();
            if (rc != 0) {
                // Secondary fallback: resolve main launcher component via `cmd package resolve-activity`
                String fallback = "monkey -p " + packageName + " -c android.intent.category.LAUNCHER 1";
                Runtime.getRuntime().exec(new String[]{"sh", "-c", fallback}).waitFor();
            }
            System.out.println("[tether-guest-agent] Launched " + packageName
                    + " via am start --display " + androidDisplayId);
            scheduleDisplay0FallbackCheck();
            return true;
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] Fallback launch failed: " + t.getMessage());
            return false;
        }
    }

    public boolean isMirroringDisplay0() {
        return false;
    }

    private void scheduleDisplay0FallbackCheck() {
        int[] delaysMs = new int[]{2500, 5000, 8000};
        for (int delay : delaysMs) {
            handler.postDelayed(() -> {
                if (closed) {
                    return;
                }
                new Thread(() -> {
                    try {
                        Process p = Runtime.getRuntime().exec(new String[]{
                                "sh", "-c", "dumpsys activity activities | grep -E 'Display #|Stack #|ResumedActivity|Task\\{|TaskRecord\\{' | grep -E 'Display #|Stack #|" + packageName + "'"
                        });
                        java.io.BufferedReader br = new java.io.BufferedReader(
                                new java.io.InputStreamReader(p.getInputStream()));
                        String line;
                        int currentDisplay = -1;
                        int currentStack = -1;
                        int display0Stack = -1;
                        boolean onTarget = false;
                        boolean onDisplay0 = false;
                        while ((line = br.readLine()) != null) {
                            if (line.contains("Display #")) {
                                int idx = line.indexOf("Display #") + 9;
                                int end = idx;
                                while (end < line.length() && Character.isDigit(line.charAt(end))) {
                                    end++;
                                }
                                if (end > idx) {
                                    currentDisplay = Integer.parseInt(line.substring(idx, end));
                                    currentStack = -1;
                                }
                            } else if (line.contains("Stack #")) {
                                int idx = line.indexOf("Stack #") + 7;
                                int end = idx;
                                while (end < line.length() && Character.isDigit(line.charAt(end))) {
                                    end++;
                                }
                                if (end > idx) {
                                    currentStack = Integer.parseInt(line.substring(idx, end));
                                }
                            } else if (line.contains(packageName)) {
                                if (currentDisplay == androidDisplayId) {
                                    onTarget = true;
                                } else if (currentDisplay == 0) {
                                    onDisplay0 = true;
                                    if (currentStack > 0) {
                                        display0Stack = currentStack;
                                    }
                                }
                            }
                        }
                        p.waitFor();
                        if (!onTarget && onDisplay0 && !closed) {
                            String cmd = (display0Stack > 0)
                                    ? "am display move-stack " + display0Stack + " " + androidDisplayId
                                    : (resolvedComponent != null)
                                        ? "am start --display " + androidDisplayId + " -n " + resolvedComponent
                                        : "am start --display " + androidDisplayId + " -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -p " + packageName;
                            System.out.println("[tether-guest-agent] " + packageName + " moved to Display #0; moving back to display " + androidDisplayId + " (" + cmd + ")");
                            Runtime.getRuntime().exec(new String[]{"sh", "-c", cmd}).waitFor();
                        }
                    } catch (Throwable ignored) {
                    }
                }, "tether-d0-check-" + hostDisplayId).start();
            }, delay);
        }
    }

    public void resize(int newWidth, int newHeight, int newDpi) {
        int w = Math.max(64, newWidth);
        int h = Math.max(64, newHeight);
        int d = Math.max(160, newDpi);
        synchronized (lock) {
            if (closed || virtualDisplay == null) {
                return;
            }
            if (w == this.width && h == this.height && d == this.dpi) {
                return;
            }
            this.width = w;
            this.height = h;
            this.dpi = d;

            if (glCapture != null) {
                glCapture.resize(w, h);
                virtualDisplay.resize(w, h, d);
            } else {
                ImageReader oldReader = this.imageReader;
                ImageReader newReader = createReader(w, h);
                this.imageReader = newReader;
                virtualDisplay.setSurface(newReader.getSurface());
                virtualDisplay.resize(w, h, d);
                if (oldReader != null) {
                    oldReader.close();
                }
            }
            System.out.println("[tether-guest-agent] Resized display hostId=" + hostDisplayId
                    + " androidId=" + androidDisplayId + " -> " + w + "x" + h + "@" + d);
        }
    }

    public int getHostDisplayId() {
        return hostDisplayId;
    }

    public int getAndroidDisplayId() {
        return androidDisplayId;
    }

    public void close() {
        synchronized (lock) {
            if (closed) {
                return;
            }
            closed = true;
            if (virtualDisplay != null) {
                virtualDisplay.release();
                virtualDisplay = null;
            }
            if (imageReader != null) {
                imageReader.close();
                imageReader = null;
            }
            if (glCapture != null) {
                glCapture.close();
                glCapture = null;
            }
            handlerThread.quitSafely();
            System.out.println("[tether-guest-agent] Closed display hostId=" + hostDisplayId);
        }
        new Thread(() -> {
            try {
                Runtime.getRuntime().exec(new String[]{"am", "force-stop", packageName}).waitFor();
            } catch (Throwable ignored) {
            }
        }, "tether-stop-" + hostDisplayId).start();
    }
}
