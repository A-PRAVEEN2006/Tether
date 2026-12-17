package com.tether.guestagent;

import java.io.BufferedOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Streams raw RGBA_8888 frames over TCP port 16667 (with optional fallback to 16666).
 * Wire format per frame:
 *   displayId (u32 big-endian)
 *   width     (u32 big-endian)
 *   height    (u32 big-endian)
 *   len       (u32 big-endian)
 *   data      (len bytes, packed RGBA_8888)
 */
public final class FrameStreamer {
    private final int port;
    private final List<ClientSink> clients = new CopyOnWriteArrayList<>();
    private final Map<Integer, FrameSnapshot> latestFrames = new ConcurrentHashMap<>();
    private final Object fallbackLock = new Object();
    private DataOutputStream fallbackSink;
    private volatile boolean running = true;
    private ServerSocket serverSocket;

    private static final class FrameSnapshot {
        final int displayId;
        int width;
        int height;
        byte[] rgba;

        FrameSnapshot(int displayId, int width, int height, byte[] rgba) {
            this.displayId = displayId;
            this.width = width;
            this.height = height;
            this.rgba = rgba;
        }

        synchronized void update(int w, int h, byte[] src) {
            this.width = w;
            this.height = h;
            if (this.rgba == null || this.rgba.length != src.length) {
                this.rgba = new byte[src.length];
            }
            System.arraycopy(src, 0, this.rgba, 0, src.length);
        }

        synchronized void writeTo(ClientSink sink) throws IOException {
            if (rgba != null && rgba.length > 0) {
                sink.writeFrame(displayId, width, height, rgba);
            }
        }
    }

    private static final class ClientSink {
        final Socket socket;
        final DataOutputStream out;

        ClientSink(Socket socket) throws IOException {
            this.socket = socket;
            this.socket.setTcpNoDelay(true);
            this.out = new DataOutputStream(new BufferedOutputStream(socket.getOutputStream(), 65536));
        }

        synchronized void writeFrame(int displayId, int width, int height, byte[] rgba) throws IOException {
            out.writeInt(displayId);
            out.writeInt(width);
            out.writeInt(height);
            out.writeInt(rgba.length);
            out.write(rgba, 0, rgba.length);
            out.flush();
        }

        void closeQuietly() {
            try {
                socket.close();
            } catch (IOException ignored) {
            }
        }
    }

    public FrameStreamer(int port) {
        this.port = port;
    }

    public void start() {
        Thread acceptThread = new Thread(this::acceptLoop, "tether-frame-accept");
        acceptThread.setDaemon(true);
        acceptThread.start();
    }

    private void acceptLoop() {
        try (ServerSocket ss = new ServerSocket(port)) {
            this.serverSocket = ss;
            System.out.println("[tether-guest-agent] FrameStreamer listening on :" + port);
            while (running) {
                Socket client = ss.accept();
                try {
                    ClientSink sink = new ClientSink(client);
                    clients.add(sink);
                    System.out.println("[tether-guest-agent] Frame client connected: " + client.getRemoteSocketAddress());
                    for (FrameSnapshot snap : latestFrames.values()) {
                        try {
                            snap.writeTo(sink);
                        } catch (IOException e) {
                            clients.remove(sink);
                            sink.closeQuietly();
                            break;
                        }
                    }
                } catch (IOException e) {
                    try {
                        client.close();
                    } catch (IOException ignored) {
                    }
                }
            }
        } catch (IOException e) {
            if (running) {
                System.err.println("[tether-guest-agent] FrameStreamer error: " + e.getMessage());
            }
        }
    }

    public void setFallbackOutput(DataOutputStream out) {
        synchronized (fallbackLock) {
            this.fallbackSink = out;
        }
    }

    public void removeDisplay(int displayId) {
        latestFrames.remove(displayId);
    }

    public void sendFrame(int displayId, int width, int height, byte[] rgba) {
        if (rgba == null || rgba.length == 0) {
            return;
        }
        FrameSnapshot snap = latestFrames.get(displayId);
        if (snap == null) {
            byte[] copy = new byte[rgba.length];
            System.arraycopy(rgba, 0, copy, 0, rgba.length);
            snap = new FrameSnapshot(displayId, width, height, copy);
            FrameSnapshot existing = latestFrames.putIfAbsent(displayId, snap);
            if (existing != null) {
                existing.update(width, height, rgba);
            }
        } else {
            snap.update(width, height, rgba);
        }

        if (!clients.isEmpty()) {
            for (ClientSink sink : clients) {
                try {
                    sink.writeFrame(displayId, width, height, rgba);
                } catch (IOException e) {
                    clients.remove(sink);
                    sink.closeQuietly();
                }
            }
            return;
        }
        synchronized (fallbackLock) {
            if (fallbackSink != null) {
                try {
                    fallbackSink.writeInt(displayId);
                    fallbackSink.writeInt(width);
                    fallbackSink.writeInt(height);
                    fallbackSink.writeInt(rgba.length);
                    fallbackSink.write(rgba, 0, rgba.length);
                    fallbackSink.flush();
                } catch (IOException e) {
                    fallbackSink = null;
                }
            }
        }
    }

    public void stop() {
        running = false;
        if (serverSocket != null) {
            try {
                serverSocket.close();
            } catch (IOException ignored) {
            }
        }
        for (ClientSink sink : clients) {
            sink.closeQuietly();
        }
        clients.clear();
    }
}
