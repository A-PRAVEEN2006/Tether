package com.tether.guestagent;

import android.graphics.SurfaceTexture;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLSurface;
import android.opengl.GLES11Ext;
import android.opengl.GLES20;
import android.os.Handler;
import android.os.Looper;
import android.view.Surface;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;

/**
 * Offscreen EGL14 + GLES20 capture fallback for VirtualDisplays whose producer
 * outputs formats rejected by ImageReader (such as BGRA_8888 / 0x5 on BlissOS 14).
 */
public final class GlSurfaceCapture {
    private static final String VERT_SHADER =
            "attribute vec2 aPos;\n"
            + "attribute vec2 aTex;\n"
            + "varying vec2 vTex;\n"
            + "void main() {\n"
            + "  gl_Position = vec4(aPos, 0.0, 1.0);\n"
            + "  vTex = aTex;\n"
            + "}\n";

    private static final String FRAG_SHADER =
            "#extension GL_OES_EGL_image_external : require\n"
            + "precision mediump float;\n"
            + "uniform samplerExternalOES uTex;\n"
            + "varying vec2 vTex;\n"
            + "void main() {\n"
            + "  gl_FragColor = texture2D(uTex, vTex);\n"
            + "}\n";

    // Standard bottom-up texture coords matching SurfaceTexture -> glReadPixels top-down output.
    private static final float[] QUAD_DATA = {
            -1f, -1f, 0f, 0f,
             1f, -1f, 1f, 0f,
            -1f,  1f, 0f, 1f,
             1f,  1f, 1f, 1f,
    };

    public interface FrameCallback {
        void onFrame(int width, int height, byte[] rgba);
    }

    private final Handler handler;
    private final FrameCallback callback;
    private int width;
    private int height;

    private EGLDisplay eglDisplay = EGL14.EGL_NO_DISPLAY;
    private EGLContext eglContext = EGL14.EGL_NO_CONTEXT;
    private EGLSurface eglSurface = EGL14.EGL_NO_SURFACE;
    private int oesTexId = 0;
    private int fboId = 0;
    private int fboTexId = 0;
    private int program = 0;
    private int aPosLoc = -1;
    private int aTexLoc = -1;
    private FloatBuffer quadBuf;
    private ByteBuffer readBuf;
    private byte[] rgbaBytes;

    private SurfaceTexture surfaceTexture;
    private Surface surface;
    private volatile boolean closed = false;
    private long lastFrameNs = 0;
    private volatile long minFrameIntervalNs = 16_666_666L; // 60 fps default

    public void setMaxFps(int fps) {
        this.minFrameIntervalNs = (fps <= 0) ? 0L : (1_000_000_000L / fps);
    }

    public GlSurfaceCapture(int width, int height, Handler handler, FrameCallback callback) {
        this.width = Math.max(64, width);
        this.height = Math.max(64, height);
        this.handler = handler;
        this.callback = callback;
    }

    public Surface initBlocking() {
        if (Looper.myLooper() == handler.getLooper()) {
            initOnHandlerThread();
            return surface;
        }
        final Object ready = new Object();
        final RuntimeException[] err = new RuntimeException[1];
        handler.post(() -> {
            try {
                initOnHandlerThread();
            } catch (Throwable t) {
                err[0] = (t instanceof RuntimeException) ? (RuntimeException) t : new RuntimeException(t);
            } finally {
                synchronized (ready) {
                    ready.notifyAll();
                }
            }
        });
        synchronized (ready) {
            while (surface == null && err[0] == null && !closed) {
                try {
                    ready.wait(5000);
                } catch (InterruptedException ignored) {
                    break;
                }
            }
        }
        if (err[0] != null) {
            throw err[0];
        }
        return surface;
    }

    public void resize(int newWidth, int newHeight) {
        final int w = Math.max(64, newWidth);
        final int h = Math.max(64, newHeight);
        handler.post(() -> {
            if (closed || eglDisplay == EGL14.EGL_NO_DISPLAY) {
                return;
            }
            if (w == width && h == height) {
                return;
            }
            width = w;
            height = h;
            makeCurrent();
            if (surfaceTexture != null) {
                surfaceTexture.setDefaultBufferSize(w, h);
            }
            allocateFboTexture(w, h);
        });
    }

    public void close() {
        closed = true;
        handler.post(this::releaseOnHandlerThread);
    }

    private void initOnHandlerThread() {
        eglDisplay = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        if (eglDisplay == EGL14.EGL_NO_DISPLAY) {
            throw new IllegalStateException("eglGetDisplay failed");
        }
        int[] vers = new int[2];
        if (!EGL14.eglInitialize(eglDisplay, vers, 0, vers, 1)) {
            throw new IllegalStateException("eglInitialize failed");
        }

        int[] configAttribs = {
                EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
                EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT,
                EGL14.EGL_RED_SIZE, 8,
                EGL14.EGL_GREEN_SIZE, 8,
                EGL14.EGL_BLUE_SIZE, 8,
                EGL14.EGL_ALPHA_SIZE, 8,
                EGL14.EGL_NONE
        };
        EGLConfig[] configs = new EGLConfig[1];
        int[] numConfigs = new int[1];
        if (!EGL14.eglChooseConfig(eglDisplay, configAttribs, 0, configs, 0, 1, numConfigs, 0)
                || numConfigs[0] == 0) {
            throw new IllegalStateException("eglChooseConfig failed");
        }

        int[] ctxAttribs = {EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE};
        eglContext = EGL14.eglCreateContext(eglDisplay, configs[0], EGL14.EGL_NO_CONTEXT, ctxAttribs, 0);
        if (eglContext == EGL14.EGL_NO_CONTEXT) {
            throw new IllegalStateException("eglCreateContext failed");
        }

        int[] pbufAttribs = {EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE};
        eglSurface = EGL14.eglCreatePbufferSurface(eglDisplay, configs[0], pbufAttribs, 0);
        if (eglSurface == EGL14.EGL_NO_SURFACE) {
            throw new IllegalStateException("eglCreatePbufferSurface failed");
        }
        makeCurrent();

        int[] tex = new int[1];
        GLES20.glGenTextures(1, tex, 0);
        oesTexId = tex[0];
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTexId);
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR);
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR);
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE);

        int[] fbo = new int[1];
        GLES20.glGenFramebuffers(1, fbo, 0);
        fboId = fbo[0];
        int[] fboTex = new int[1];
        GLES20.glGenTextures(1, fboTex, 0);
        fboTexId = fboTex[0];
        allocateFboTexture(width, height);

        program = buildProgram(VERT_SHADER, FRAG_SHADER);
        aPosLoc = GLES20.glGetAttribLocation(program, "aPos");
        aTexLoc = GLES20.glGetAttribLocation(program, "aTex");

        quadBuf = ByteBuffer.allocateDirect(QUAD_DATA.length * 4)
                .order(ByteOrder.nativeOrder())
                .asFloatBuffer();
        quadBuf.put(QUAD_DATA).position(0);

        surfaceTexture = new SurfaceTexture(oesTexId);
        surfaceTexture.setDefaultBufferSize(width, height);
        surfaceTexture.setOnFrameAvailableListener(this::onFrameAvailable, handler);
        surface = new Surface(surfaceTexture);
    }

    private void allocateFboTexture(int w, int h) {
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, fboTexId);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_NEAREST);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_NEAREST);
        GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, w, h, 0,
                GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null);
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, fboId);
        GLES20.glFramebufferTexture2D(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0,
                GLES20.GL_TEXTURE_2D, fboTexId, 0);
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0);
    }

    private void onFrameAvailable(SurfaceTexture st) {
        if (closed) {
            return;
        }
        try {
            makeCurrent();
            st.updateTexImage();

            long nowNs = System.nanoTime();
            long interval = minFrameIntervalNs;
            if (interval > 0 && lastFrameNs != 0 && (nowNs - lastFrameNs) < interval) {
                return;
            }
            lastFrameNs = nowNs;

            int w = width;
            int h = height;
            int expectedBytes = w * h * 4;
            if (readBuf == null || readBuf.capacity() != expectedBytes) {
                readBuf = ByteBuffer.allocateDirect(expectedBytes).order(ByteOrder.nativeOrder());
                rgbaBytes = new byte[expectedBytes];
            }

            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, fboId);
            GLES20.glViewport(0, 0, w, h);
            GLES20.glUseProgram(program);

            GLES20.glActiveTexture(GLES20.GL_TEXTURE0);
            GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTexId);

            quadBuf.position(0);
            GLES20.glEnableVertexAttribArray(aPosLoc);
            GLES20.glVertexAttribPointer(aPosLoc, 2, GLES20.GL_FLOAT, false, 16, quadBuf);

            quadBuf.position(2);
            GLES20.glEnableVertexAttribArray(aTexLoc);
            GLES20.glVertexAttribPointer(aTexLoc, 2, GLES20.GL_FLOAT, false, 16, quadBuf);

            GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4);

            readBuf.clear();
            GLES20.glReadPixels(0, 0, w, h, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, readBuf);
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0);

            readBuf.rewind();
            readBuf.get(rgbaBytes, 0, expectedBytes);
            callback.onFrame(w, h, rgbaBytes);
        } catch (Throwable t) {
            if (!closed) {
                System.err.println("[tether-guest-agent] GlSurfaceCapture frame error: " + t.getMessage());
            }
        }
    }

    private void makeCurrent() {
        if (!EGL14.eglMakeCurrent(eglDisplay, eglSurface, eglSurface, eglContext)) {
            throw new IllegalStateException("eglMakeCurrent failed");
        }
    }

    private void releaseOnHandlerThread() {
        if (surface != null) {
            surface.release();
            surface = null;
        }
        if (surfaceTexture != null) {
            surfaceTexture.release();
            surfaceTexture = null;
        }
        if (eglDisplay != EGL14.EGL_NO_DISPLAY) {
            EGL14.eglMakeCurrent(eglDisplay, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
            if (eglSurface != EGL14.EGL_NO_SURFACE) {
                EGL14.eglDestroySurface(eglDisplay, eglSurface);
            }
            if (eglContext != EGL14.EGL_NO_CONTEXT) {
                EGL14.eglDestroyContext(eglDisplay, eglContext);
            }
            EGL14.eglTerminate(eglDisplay);
            eglDisplay = EGL14.EGL_NO_DISPLAY;
            eglContext = EGL14.EGL_NO_CONTEXT;
            eglSurface = EGL14.EGL_NO_SURFACE;
        }
    }

    private static int buildProgram(String vsSrc, String fsSrc) {
        int vs = compileShader(GLES20.GL_VERTEX_SHADER, vsSrc);
        int fs = compileShader(GLES20.GL_FRAGMENT_SHADER, fsSrc);
        int prog = GLES20.glCreateProgram();
        GLES20.glAttachShader(prog, vs);
        GLES20.glAttachShader(prog, fs);
        GLES20.glLinkProgram(prog);
        return prog;
    }

    private static int compileShader(int type, String src) {
        int shader = GLES20.glCreateShader(type);
        GLES20.glShaderSource(shader, src);
        GLES20.glCompileShader(shader);
        return shader;
    }
}
