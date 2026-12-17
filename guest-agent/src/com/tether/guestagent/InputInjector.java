package com.tether.guestagent;

import android.hardware.input.InputManager;
import android.os.SystemClock;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import java.lang.reflect.Method;

/**
 * Injects mouse, touch, scroll, keyboard, and gamepad events scoped to a target Android displayId
 * using {@code InputManager.injectInputEvent} via reflection.
 */
public final class InputInjector {
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;

    private final InputManager inputManager;
    private final Method injectMethod;
    private final Method setDisplayIdMethod;

    private long touchDownTime = 0;
    private boolean mouseLeftDown = false;
    private int lastGamepadButtons = 0;
    private boolean shiftDown = false;
    private boolean ctrlDown = false;
    private boolean altDown = false;

    private static final class PointerState {
        int id;
        float x;
        float y;
    }

    private final SparseArray<PointerState> activePointers = new SparseArray<>();

    public InputInjector(InputManager inputManager) {
        this.inputManager = inputManager;
        Method inject = null;
        Method setDisplay = null;
        try {
            inject = InputManager.class.getMethod("injectInputEvent", InputEvent.class, int.class);
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] InputManager.injectInputEvent unavailable: " + t.getMessage());
        }
        try {
            setDisplay = InputEvent.class.getMethod("setDisplayId", int.class);
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] InputEvent.setDisplayId unavailable: " + t.getMessage());
        }
        this.injectMethod = inject;
        this.setDisplayIdMethod = setDisplay;
    }

    public void handleInputCommand(int androidDisplayId, String[] parts) {
        if (parts.length < 3 || injectMethod == null) {
            return;
        }
        String type = parts[2];
        try {
            switch (type) {
                case "MOUSE_MOVE":
                    if (parts.length >= 5) {
                        float x = Float.parseFloat(parts[3]);
                        float y = Float.parseFloat(parts[4]);
                        injectMouseMove(androidDisplayId, x, y);
                    }
                    break;
                case "MOUSE_BTN":
                    if (parts.length >= 7) {
                        String btn = parts[3];
                        String act = parts[4];
                        float x = Float.parseFloat(parts[5]);
                        float y = Float.parseFloat(parts[6]);
                        injectMouseButton(androidDisplayId, btn, act, x, y);
                    }
                    break;
                case "SCROLL":
                    if (parts.length >= 7) {
                        float dx = Float.parseFloat(parts[3]);
                        float dy = Float.parseFloat(parts[4]);
                        float x = Float.parseFloat(parts[5]);
                        float y = Float.parseFloat(parts[6]);
                        injectScroll(androidDisplayId, dx, dy, x, y);
                    }
                    break;
                case "KEY":
                    if (parts.length >= 7) {
                        int vk = Integer.parseInt(parts[3]);
                        int scan = Integer.parseInt(parts[4]);
                        boolean down = "DOWN".equalsIgnoreCase(parts[5]);
                        boolean repeat = Boolean.parseBoolean(parts[6]);
                        injectKey(androidDisplayId, vk, scan, down, repeat);
                    }
                    break;
                case "TOUCH":
                    if (parts.length >= 7) {
                        int pointerId = Integer.parseInt(parts[3]);
                        String act = parts[4];
                        float x = Float.parseFloat(parts[5]);
                        float y = Float.parseFloat(parts[6]);
                        injectTouch(androidDisplayId, pointerId, act, x, y);
                    }
                    break;
                case "GAMEPAD":
                    if (parts.length >= 11) {
                        int buttons = Integer.parseInt(parts[4]);
                        int lt = Integer.parseInt(parts[5]);
                        int rt = Integer.parseInt(parts[6]);
                        int lx = Integer.parseInt(parts[7]);
                        int ly = Integer.parseInt(parts[8]);
                        int rx = Integer.parseInt(parts[9]);
                        int ry = Integer.parseInt(parts[10]);
                        injectGamepad(androidDisplayId, buttons, lt, rt, lx, ly, rx, ry);
                    }
                    break;
                case "NAV":
                    if (parts.length >= 4) {
                        int keyCode = KeyEvent.KEYCODE_BACK;
                        if ("HOME".equalsIgnoreCase(parts[3])) {
                            keyCode = KeyEvent.KEYCODE_HOME;
                        } else if ("RECENTS".equalsIgnoreCase(parts[3])) {
                            keyCode = KeyEvent.KEYCODE_APP_SWITCH;
                        }
                        injectKeyEvent(androidDisplayId, keyCode, KeyEvent.ACTION_DOWN, 0, InputDevice.SOURCE_KEYBOARD);
                        injectKeyEvent(androidDisplayId, keyCode, KeyEvent.ACTION_UP, 0, InputDevice.SOURCE_KEYBOARD);
                    }
                    break;
                default:
                    break;
            }
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] Input injection error (" + type + "): " + t.getMessage());
        }
    }

    private void injectMouseMove(int displayId, float x, float y) {
        long now = SystemClock.uptimeMillis();
        if (mouseLeftDown) {
            injectSinglePointer(displayId, MotionEvent.ACTION_MOVE, touchDownTime, now, x, y, InputDevice.SOURCE_TOUCHSCREEN);
        } else {
            injectSinglePointer(displayId, MotionEvent.ACTION_HOVER_MOVE, now, now, x, y, InputDevice.SOURCE_MOUSE);
        }
    }

    private void injectMouseButton(int displayId, String btn, String act, float x, float y) {
        long now = SystemClock.uptimeMillis();
        boolean down = "DOWN".equalsIgnoreCase(act);
        if ("LEFT".equalsIgnoreCase(btn)) {
            if (down) {
                mouseLeftDown = true;
                touchDownTime = now;
                injectSinglePointer(displayId, MotionEvent.ACTION_DOWN, touchDownTime, now, x, y, InputDevice.SOURCE_TOUCHSCREEN);
            } else {
                mouseLeftDown = false;
                injectSinglePointer(displayId, MotionEvent.ACTION_UP, touchDownTime, now, x, y, InputDevice.SOURCE_TOUCHSCREEN);
            }
        } else if ("RIGHT".equalsIgnoreCase(btn) || "X1".equalsIgnoreCase(btn)) {
            // Map right-click / back mouse button to Android BACK key
            injectKeyEvent(displayId, KeyEvent.KEYCODE_BACK, down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, 0, InputDevice.SOURCE_KEYBOARD);
        } else if ("MIDDLE".equalsIgnoreCase(btn)) {
            injectKeyEvent(displayId, KeyEvent.KEYCODE_HOME, down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, 0, InputDevice.SOURCE_KEYBOARD);
        }
    }

    private void injectScroll(int displayId, float dx, float dy, float x, float y) {
        long now = SystemClock.uptimeMillis();
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        coords[0].x = x;
        coords[0].y = y;
        coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, dx);
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, dy);

        MotionEvent ev = MotionEvent.obtain(
                now, now, MotionEvent.ACTION_SCROLL, 1, props, coords,
                0, 0, 1.0f, 1.0f, 0, 0, InputDevice.SOURCE_MOUSE, 0);
        inject(displayId, ev);
    }

    private synchronized void injectTouch(int displayId, int pointerId, String act, float x, float y) {
        long now = SystemClock.uptimeMillis();
        int action;
        if ("DOWN".equalsIgnoreCase(act)) {
            PointerState ps = new PointerState();
            ps.id = pointerId;
            ps.x = x;
            ps.y = y;
            boolean first = activePointers.size() == 0;
            activePointers.put(pointerId, ps);
            if (first) {
                touchDownTime = now;
                action = MotionEvent.ACTION_DOWN;
            } else {
                int idx = activePointers.indexOfKey(pointerId);
                action = MotionEvent.ACTION_POINTER_DOWN | (idx << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
            }
            emitMultiTouch(displayId, action, now);
        } else if ("MOVE".equalsIgnoreCase(act)) {
            PointerState ps = activePointers.get(pointerId);
            if (ps == null) {
                ps = new PointerState();
                ps.id = pointerId;
                activePointers.put(pointerId, ps);
            }
            ps.x = x;
            ps.y = y;
            emitMultiTouch(displayId, MotionEvent.ACTION_MOVE, now);
        } else if ("UP".equalsIgnoreCase(act)) {
            int idx = activePointers.indexOfKey(pointerId);
            if (idx < 0) {
                return;
            }
            PointerState ps = activePointers.valueAt(idx);
            ps.x = x;
            ps.y = y;
            if (activePointers.size() == 1) {
                action = MotionEvent.ACTION_UP;
            } else {
                action = MotionEvent.ACTION_POINTER_UP | (idx << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
            }
            emitMultiTouch(displayId, action, now);
            activePointers.removeAt(idx);
        }
    }

    private void emitMultiTouch(int displayId, int action, long eventTime) {
        int count = activePointers.size();
        if (count == 0) {
            return;
        }
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[count];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];
        for (int i = 0; i < count; i++) {
            PointerState ps = activePointers.valueAt(i);
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = ps.id;
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = ps.x;
            coords[i].y = ps.y;
            coords[i].pressure = 1.0f;
            coords[i].size = 1.0f;
        }
        MotionEvent ev = MotionEvent.obtain(
                touchDownTime, eventTime, action, count, props, coords,
                0, 0, 1.0f, 1.0f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        inject(displayId, ev);
    }

    private void injectSinglePointer(int displayId, int action, long downTime, long eventTime, float x, float y, int source) {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = (source == InputDevice.SOURCE_MOUSE)
                ? MotionEvent.TOOL_TYPE_MOUSE
                : MotionEvent.TOOL_TYPE_FINGER;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_HOVER_MOVE) ? 0.0f : 1.0f;
        coords[0].size = 1.0f;

        MotionEvent ev = MotionEvent.obtain(
                downTime, eventTime, action, 1, props, coords,
                0, 0, 1.0f, 1.0f, 0, 0, source, 0);
        inject(displayId, ev);
    }

    private void injectKey(int displayId, int vkCode, int scanCode, boolean down, boolean repeat) {
        if (vkCode == 0x10 || vkCode == 0xA0 || vkCode == 0xA1) {
            shiftDown = down;
        } else if (vkCode == 0x11 || vkCode == 0xA2 || vkCode == 0xA3) {
            ctrlDown = down;
        } else if (vkCode == 0x12 || vkCode == 0xA4 || vkCode == 0xA5) {
            altDown = down;
        }

        int keyCode = mapWin32VkToAndroidKeyCode(vkCode);
        if (keyCode == KeyEvent.KEYCODE_UNKNOWN) {
            return;
        }
        int action = down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP;
        int repeatCount = (down && repeat) ? 1 : 0;
        injectKeyEvent(displayId, keyCode, action, repeatCount, InputDevice.SOURCE_KEYBOARD);
    }

    private int currentMetaState() {
        int meta = 0;
        if (shiftDown) {
            meta |= KeyEvent.META_SHIFT_ON | KeyEvent.META_SHIFT_LEFT_ON;
        }
        if (ctrlDown) {
            meta |= KeyEvent.META_CTRL_ON | KeyEvent.META_CTRL_LEFT_ON;
        }
        if (altDown) {
            meta |= KeyEvent.META_ALT_ON | KeyEvent.META_ALT_LEFT_ON;
        }
        return meta;
    }

    private void injectKeyEvent(int displayId, int keyCode, int action, int repeatCount, int source) {
        long now = SystemClock.uptimeMillis();
        int meta = (source == InputDevice.SOURCE_KEYBOARD) ? currentMetaState() : 0;
        KeyEvent ev = new KeyEvent(now, now, action, keyCode, repeatCount, meta, -1, 0, 0, source);
        inject(displayId, ev);
    }

    private void injectGamepad(int displayId, int buttons, int lt, int rt, int lx, int ly, int rx, int ry) {
        long now = SystemClock.uptimeMillis();
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[]{new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_UNKNOWN;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[]{new MotionEvent.PointerCoords()};
        coords[0].setAxisValue(MotionEvent.AXIS_X, normalizeThumb(lx));
        coords[0].setAxisValue(MotionEvent.AXIS_Y, -normalizeThumb(ly));
        coords[0].setAxisValue(MotionEvent.AXIS_Z, normalizeThumb(rx));
        coords[0].setAxisValue(MotionEvent.AXIS_RZ, -normalizeThumb(ry));
        coords[0].setAxisValue(MotionEvent.AXIS_LTRIGGER, (lt & 0xFF) / 255.0f);
        coords[0].setAxisValue(MotionEvent.AXIS_RTRIGGER, (rt & 0xFF) / 255.0f);

        MotionEvent ev = MotionEvent.obtain(
                now, now, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1.0f, 1.0f, 0, 0, InputDevice.SOURCE_JOYSTICK, 0);
        inject(displayId, ev);

        // Emit KeyEvents for XInput button mask changes
        int changed = buttons ^ lastGamepadButtons;
        if (changed != 0) {
            emitGamepadButton(displayId, changed, buttons, 0x1000, KeyEvent.KEYCODE_BUTTON_A);
            emitGamepadButton(displayId, changed, buttons, 0x2000, KeyEvent.KEYCODE_BUTTON_B);
            emitGamepadButton(displayId, changed, buttons, 0x4000, KeyEvent.KEYCODE_BUTTON_X);
            emitGamepadButton(displayId, changed, buttons, 0x8000, KeyEvent.KEYCODE_BUTTON_Y);
            emitGamepadButton(displayId, changed, buttons, 0x0100, KeyEvent.KEYCODE_BUTTON_L1);
            emitGamepadButton(displayId, changed, buttons, 0x0200, KeyEvent.KEYCODE_BUTTON_R1);
            emitGamepadButton(displayId, changed, buttons, 0x0010, KeyEvent.KEYCODE_BUTTON_START);
            emitGamepadButton(displayId, changed, buttons, 0x0020, KeyEvent.KEYCODE_BUTTON_SELECT);
            emitGamepadButton(displayId, changed, buttons, 0x0040, KeyEvent.KEYCODE_BUTTON_THUMBL);
            emitGamepadButton(displayId, changed, buttons, 0x0080, KeyEvent.KEYCODE_BUTTON_THUMBR);
            emitGamepadButton(displayId, changed, buttons, 0x0001, KeyEvent.KEYCODE_DPAD_UP);
            emitGamepadButton(displayId, changed, buttons, 0x0002, KeyEvent.KEYCODE_DPAD_DOWN);
            emitGamepadButton(displayId, changed, buttons, 0x0004, KeyEvent.KEYCODE_DPAD_LEFT);
            emitGamepadButton(displayId, changed, buttons, 0x0008, KeyEvent.KEYCODE_DPAD_RIGHT);
            lastGamepadButtons = buttons;
        }
    }

    private void emitGamepadButton(int displayId, int changed, int current, int mask, int keyCode) {
        if ((changed & mask) != 0) {
            boolean down = (current & mask) != 0;
            injectKeyEvent(displayId, keyCode, down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, 0, InputDevice.SOURCE_GAMEPAD);
        }
    }

    private static float normalizeThumb(int val) {
        return Math.max(-1.0f, Math.min(1.0f, val / 32767.0f));
    }

    private void inject(int displayId, InputEvent ev) {
        try {
            if (setDisplayIdMethod != null && displayId >= 0) {
                setDisplayIdMethod.invoke(ev, displayId);
            }
            injectMethod.invoke(inputManager, ev, INJECT_INPUT_EVENT_MODE_ASYNC);
        } catch (Throwable t) {
            System.err.println("[tether-guest-agent] injectInputEvent failed: " + t.getMessage());
        } finally {
            if (ev instanceof MotionEvent) {
                ((MotionEvent) ev).recycle();
            }
        }
    }

    private static int mapWin32VkToAndroidKeyCode(int vk) {
        if (vk >= 'A' && vk <= 'Z') {
            return KeyEvent.KEYCODE_A + (vk - 'A');
        }
        if (vk >= '0' && vk <= '9') {
            return KeyEvent.KEYCODE_0 + (vk - '0');
        }
        if (vk >= 0x70 && vk <= 0x7B) { // F1..F12
            return KeyEvent.KEYCODE_F1 + (vk - 0x70);
        }
        switch (vk) {
            case 0x08: return KeyEvent.KEYCODE_DEL;         // VK_BACK
            case 0x09: return KeyEvent.KEYCODE_TAB;         // VK_TAB
            case 0x0D: return KeyEvent.KEYCODE_ENTER;       // VK_RETURN
            case 0x10:
            case 0xA0:
            case 0xA1: return KeyEvent.KEYCODE_SHIFT_LEFT;  // VK_SHIFT / LSHIFT / RSHIFT
            case 0x11:
            case 0xA2:
            case 0xA3: return KeyEvent.KEYCODE_CTRL_LEFT;   // VK_CONTROL / LCONTROL / RCONTROL
            case 0x12:
            case 0xA4:
            case 0xA5: return KeyEvent.KEYCODE_ALT_LEFT;    // VK_MENU / LMENU / RMENU
            case 0x1B: return KeyEvent.KEYCODE_ESCAPE;      // VK_ESCAPE
            case 0x20: return KeyEvent.KEYCODE_SPACE;       // VK_SPACE
            case 0x21: return KeyEvent.KEYCODE_PAGE_UP;     // VK_PRIOR
            case 0x22: return KeyEvent.KEYCODE_PAGE_DOWN;   // VK_NEXT
            case 0x23: return KeyEvent.KEYCODE_MOVE_END;    // VK_END
            case 0x24: return KeyEvent.KEYCODE_MOVE_HOME;   // VK_HOME
            case 0x25: return KeyEvent.KEYCODE_DPAD_LEFT;   // VK_LEFT
            case 0x26: return KeyEvent.KEYCODE_DPAD_UP;     // VK_UP
            case 0x27: return KeyEvent.KEYCODE_DPAD_RIGHT;  // VK_RIGHT
            case 0x28: return KeyEvent.KEYCODE_DPAD_DOWN;   // VK_DOWN
            case 0x2E: return KeyEvent.KEYCODE_FORWARD_DEL; // VK_DELETE
            case 0xBA: return KeyEvent.KEYCODE_SEMICOLON;   // VK_OEM_1
            case 0xBB: return KeyEvent.KEYCODE_EQUALS;      // VK_OEM_PLUS
            case 0xBC: return KeyEvent.KEYCODE_COMMA;       // VK_OEM_COMMA
            case 0xBD: return KeyEvent.KEYCODE_MINUS;       // VK_OEM_MINUS
            case 0xBE: return KeyEvent.KEYCODE_PERIOD;      // VK_OEM_PERIOD
            case 0xBF: return KeyEvent.KEYCODE_SLASH;       // VK_OEM_2
            case 0xC0: return KeyEvent.KEYCODE_GRAVE;       // VK_OEM_3
            case 0xDB: return KeyEvent.KEYCODE_LEFT_BRACKET;  // VK_OEM_4
            case 0xDC: return KeyEvent.KEYCODE_BACKSLASH;   // VK_OEM_5
            case 0xDD: return KeyEvent.KEYCODE_RIGHT_BRACKET; // VK_OEM_6
            case 0xDE: return KeyEvent.KEYCODE_APOSTROPHE;  // VK_OEM_7
            default: return KeyEvent.KEYCODE_UNKNOWN;
        }
    }
}
