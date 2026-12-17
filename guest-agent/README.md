# Tether Guest Agent (Milestone 2+)

Privileged Android companion daemon/APK installed into the headless Android-x86_64 guest:
1. Creates/resizes a `VirtualDisplay` per launched Windows app window (`DisplayManager.createVirtualDisplay`).
2. Launches the target package onto that display via `ActivityOptions.setLaunchDisplayId(displayId)`.
3. Captures `ImageReader` / `Surface` frames and streams them over virtio-serial / TCP (or `ivshmem` in Milestone 3) to `tetherd`.
4. Injects mouse, keyboard, scroll, and touch events scoped to `displayId` via `InputManager.injectInputEvent`.
