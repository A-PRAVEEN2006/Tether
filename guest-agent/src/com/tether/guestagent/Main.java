package com.tether.guestagent;

import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.util.Base64;
import android.view.Display;
import android.hardware.display.DisplayManager;
import android.hardware.input.InputManager;
import android.os.Looper;
import android.os.Process;

import java.io.BufferedReader;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.lang.reflect.Method;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Tether Guest Agent entrypoint, launched as root via:
 *   CLASSPATH=/data/local/tmp/tether-guest-agent.jar app_process /data/local/tmp com.tether.guestagent.Main
 */
public final class Main {
    public static final int CONTROL_PORT = 16666;
    public static final int FRAME_PORT = 16667;

    private final Context context;
    private final DisplayManager displayManager;
    private final InputInjector inputInjector;
    private final ClipboardHelper clipboardHelper;
    private final FrameStreamer frameStreamer;
    private final Map<Integer, DisplaySession> sessionsByHostId = new ConcurrentHashMap<>();
    private final AtomicInteger nextHostDisplayId = new AtomicInteger(1);
    private volatile int maxFps = 60;

    private Main(Context context, DisplayManager displayManager, InputManager inputManager) {
        this.context = context;
        this.displayManager = displayManager;
        this.inputInjector = new InputInjector(inputManager);
        this.clipboardHelper = new ClipboardHelper(context);
        this.frameStreamer = new FrameStreamer(FRAME_PORT);
    }

    public static void main(String[] args) {
        try {
            Looper.prepareMainLooper();
        } catch (IllegalStateException ignored) {
            // Main looper already prepared
        }

        Context context = obtainSystemContext();
        if (context == null) {
            System.err.println("[tether-guest-agent] Failed to obtain Android system Context");
            System.exit(1);
            return;
        }

        DisplayManager dm = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
        InputManager im = obtainInputManager(context);
        if (dm == null || im == null) {
            System.err.println("[tether-guest-agent] Missing DisplayManager or InputManager");
            System.exit(1);
            return;
        }

        Main agent = new Main(context, dm, im);
        agent.start();
        Looper.loop();
    }

    private void start() {
        frameStreamer.start();
        Thread controlThread = new Thread(this::controlAcceptLoop, "tether-control-accept");
        controlThread.setDaemon(false);
        controlThread.start();
    }

    private void controlAcceptLoop() {
        try (ServerSocket ss = new ServerSocket(CONTROL_PORT)) {
            System.out.println("[tether-guest-agent] Control server listening on :" + CONTROL_PORT);
            while (true) {
                Socket client = ss.accept();
                Thread clientThread = new Thread(() -> handleClient(client), "tether-ctrl-client");
                clientThread.setDaemon(true);
                clientThread.start();
            }
        } catch (IOException e) {
            System.err.println("[tether-guest-agent] Control server failed: " + e.getMessage());
        }
    }

    private void handleClient(Socket client) {
        System.out.println("[tether-guest-agent] Control client connected: " + client.getRemoteSocketAddress());
        try {
            client.setTcpNoDelay(true);
            BufferedReader reader = new BufferedReader(
                    new InputStreamReader(client.getInputStream(), StandardCharsets.UTF_8));
            DataOutputStream rawOut = new DataOutputStream(client.getOutputStream());
            PrintWriter textOut = new PrintWriter(
                    new OutputStreamWriter(client.getOutputStream(), StandardCharsets.UTF_8), true);
            frameStreamer.setFallbackOutput(rawOut);

            String line;
            while ((line = reader.readLine()) != null) {
                line = line.trim();
                if (line.isEmpty()) {
                    continue;
                }
                try {
                    handleCommand(line, textOut);
                } catch (Throwable t) {
                    System.err.println("[tether-guest-agent] Command failed (" + line + "): " + t);
                    t.printStackTrace(System.err);
                }
            }
        } catch (IOException e) {
            System.out.println("[tether-guest-agent] Control client disconnected: " + e.getMessage());
        } finally {
            try {
                client.close();
            } catch (IOException ignored) {
            }
        }
    }

    private void handleCommand(String line, PrintWriter textOut) {
        if (line.startsWith("CLIPBOARD_SET ")) {
            String text = line.substring("CLIPBOARD_SET ".length());
            clipboardHelper.setText(text);
            return;
        }
        if ("CLIPBOARD_GET".equals(line)) {
            String text = clipboardHelper.getText();
            textOut.println(text.replace('\n', ' ').replace('\r', ' '));
            textOut.flush();
            return;
        }

        String[] parts = line.split("\\s+");
        if (parts.length == 0) {
            return;
        }
        String cmd = parts[0];
        switch (cmd) {
            case "LAUNCH":
                handleLaunch(parts, textOut);
                break;
            case "RESIZE":
                handleResize(parts);
                break;
            case "INPUT":
                handleInput(parts);
                break;
            case "CLOSE":
                handleClose(parts);
                break;
            case "LIST_APPS":
                handleListApps(parts, textOut);
                break;
            case "SET_FPS":
                handleSetFps(parts);
                break;
            default:
                System.err.println("[tether-guest-agent] Unknown command: " + line);
                break;
        }
    }

    private void handleListApps(String[] parts, PrintWriter textOut) {
        boolean includeSystem = parts.length >= 2 && "all".equalsIgnoreCase(parts[1]);
        PackageManager pm = context.getPackageManager();
        Intent mainIntent = new Intent(Intent.ACTION_MAIN, null);
        mainIntent.addCategory(Intent.CATEGORY_LAUNCHER);
        java.util.List<ResolveInfo> resolved = pm.queryIntentActivities(mainIntent, 0);
        java.util.Set<String> seen = new java.util.HashSet<>();
        for (ResolveInfo ri : resolved) {
            if (ri.activityInfo == null || ri.activityInfo.packageName == null) {
                continue;
            }
            String pkg = ri.activityInfo.packageName;
            if (!seen.add(pkg)) {
                continue;
            }
            ApplicationInfo appInfo = ri.activityInfo.applicationInfo;
            boolean isSystem = appInfo != null
                    && ((appInfo.flags & ApplicationInfo.FLAG_SYSTEM) != 0
                    || (appInfo.flags & ApplicationInfo.FLAG_UPDATED_SYSTEM_APP) != 0);
            if (!includeSystem && isSystem) {
                continue;
            }
            CharSequence cs = ri.loadLabel(pm);
            String label = (cs != null && cs.length() > 0) ? cs.toString() : pkg;
            label = label.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ').trim();
            String iconB64 = encodeAppIconBase64(ri, pm);
            textOut.println("APP\t" + pkg + "\t" + label + "\t" + iconB64);
        }
        textOut.println("END_APPS");
        textOut.flush();
    }

    private static String encodeAppIconBase64(ResolveInfo ri, PackageManager pm) {
        try {
            Drawable d = ri.loadIcon(pm);
            if (d == null) {
                return "";
            }
            Bitmap bmp = Bitmap.createBitmap(48, 48, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(bmp);
            d.setBounds(0, 0, 48, 48);
            d.draw(canvas);
            java.io.ByteArrayOutputStream baos = new java.io.ByteArrayOutputStream();
            bmp.compress(Bitmap.CompressFormat.PNG, 90, baos);
            bmp.recycle();
            return Base64.encodeToString(baos.toByteArray(), Base64.NO_WRAP);
        } catch (Throwable t) {
            return "";
        }
    }

    private void handleLaunch(String[] parts, PrintWriter textOut) {
        if (parts.length < 2) {
            return;
        }
        String pkg = parts[1];
        int reqW = parts.length >= 3 ? parseIntOr(parts[2], 480) : 480;
        int reqH = parts.length >= 4 ? parseIntOr(parts[3], 854) : 854;
        int dpi = parts.length >= 5 ? parseIntOr(parts[4], 240) : 240;

        int[] dims = resolvePreferredDimensions(pkg, reqW, reqH);
        int w = dims[0];
        int h = dims[1];

        int hostDisplayId = nextHostDisplayId.getAndIncrement();
        DisplaySession session = new DisplaySession(
                hostDisplayId, pkg, w, h, dpi, context, displayManager, frameStreamer);
        session.setMaxFps(this.maxFps);
        sessionsByHostId.put(hostDisplayId, session);
        session.launchApp();
        textOut.println("OK " + hostDisplayId + " " + w + " " + h);
        textOut.flush();
    }

    private int[] resolvePreferredDimensions(String pkg, int reqW, int reqH) {
        int shortSide = Math.min(reqW, reqH);
        int longSide = Math.max(reqW, reqH);
        try {
            PackageManager pm = context.getPackageManager();
            Intent launchIntent = pm.getLaunchIntentForPackage(pkg);
            if (launchIntent != null) {
                ResolveInfo ri = pm.resolveActivity(launchIntent, 0);
                if (ri != null && ri.activityInfo != null) {
                    int ori = ri.activityInfo.screenOrientation;
                    boolean landscape = (ori == ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
                            || ori == ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                            || ori == ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
                            || ori == ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
                    if (landscape) {
                        return new int[]{Math.max(960, longSide), Math.max(540, shortSide)};
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return new int[]{shortSide, longSide};
    }

    private void handleResize(String[] parts) {
        if (parts.length < 5) {
            return;
        }
        int id = parseIntOr(parts[1], -1);
        int w = parseIntOr(parts[2], 480);
        int h = parseIntOr(parts[3], 854);
        int dpi = parseIntOr(parts[4], 240);
        DisplaySession session = findSession(id);
        if (session != null) {
            session.resize(w, h, dpi);
        }
    }

    private void handleInput(String[] parts) {
        if (parts.length < 3) {
            return;
        }
        int id = parseIntOr(parts[1], -1);
        DisplaySession session = findSession(id);
        int androidDisplayId = (session != null)
                ? (session.isMirroringDisplay0() ? Display.DEFAULT_DISPLAY : session.getAndroidDisplayId())
                : id;
        inputInjector.handleInputCommand(androidDisplayId, parts);
    }

    private void handleClose(String[] parts) {
        if (parts.length < 2) {
            return;
        }
        int id = parseIntOr(parts[1], -1);
        DisplaySession session = sessionsByHostId.remove(id);
        if (session == null) {
            session = findSession(id);
            if (session != null) {
                sessionsByHostId.remove(session.getHostDisplayId());
            }
        }
        if (session != null) {
            frameStreamer.removeDisplay(session.getHostDisplayId());
            session.close();
        }
    }

    private void handleSetFps(String[] parts) {
        if (parts.length < 2) {
            return;
        }
        int fps = parseIntOr(parts[1], 60);
        if (fps < 0) {
            fps = 0;
        }
        this.maxFps = fps;
        for (DisplaySession session : sessionsByHostId.values()) {
            session.setMaxFps(fps);
        }
        System.out.println("[tether-guest-agent] FPS limiter set to " + (fps == 0 ? "unlimited" : fps));
    }

    private DisplaySession findSession(int id) {
        DisplaySession byHost = sessionsByHostId.get(id);
        if (byHost != null) {
            return byHost;
        }
        for (DisplaySession s : sessionsByHostId.values()) {
            if (s.getAndroidDisplayId() == id) {
                return s;
            }
        }
        return null;
    }

    private static int parseIntOr(String s, int fallback) {
        try {
            return Integer.parseInt(s);
        } catch (NumberFormatException e) {
            return fallback;
        }
    }

    private static Context obtainSystemContext() {
        try {
            Class<?> atClass = Class.forName("android.app.ActivityThread");
            Method systemMain = atClass.getMethod("systemMain");
            Object thread = systemMain.invoke(null);
            Method getSystemContext = atClass.getMethod("getSystemContext");
            Context sysCtx = (Context) getSystemContext.invoke(thread);
            if (sysCtx != null && Process.myUid() == 2000) {
                try {
                    return sysCtx.createPackageContext("com.android.shell", 0);
                } catch (Throwable t) {
                    System.err.println("[tether-guest-agent] createPackageContext(com.android.shell) failed: " + t.getMessage());
                }
            }
            return sysCtx;
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] ActivityThread.systemMain failed: " + t.getMessage());
            return null;
        }
    }

    private static InputManager obtainInputManager(Context context) {
        try {
            InputManager im = (InputManager) context.getSystemService(Context.INPUT_SERVICE);
            if (im != null) {
                return im;
            }
        } catch (Throwable ignored) {
        }
        try {
            Method getInstance = InputManager.class.getMethod("getInstance");
            return (InputManager) getInstance.invoke(null);
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] InputManager.getInstance failed: " + t.getMessage());
            return null;
        }
    }
}
