import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ApkMetadata,
  AppEntry,
  DaemonStatus,
  KeymapperConfig,
  VmProfile,
} from "../types";

export const isTauri = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export async function getDaemonStatus(): Promise<DaemonStatus> {
  if (!isTauri()) {
    return {
      daemon_connected: false,
      vm_running: false,
      adb_connected: false,
      message: "Browser preview mode",
    };
  }
  return invoke<DaemonStatus>("get_daemon_status");
}

export async function bootVm(profileName: string): Promise<string> {
  return invoke<string>("boot_vm", { profileName });
}

export async function shutdownVm(profileName: string): Promise<string> {
  return invoke<string>("shutdown_vm", { profileName });
}

export async function getVmProfile(profileName: string): Promise<VmProfile> {
  if (!isTauri()) {
    return {
      name: profileName,
      cpus: 4,
      memory_mb: 4096,
      disk_image: "data/profiles/default/android.qcow2",
      adb_port: 15555,
      qmp_port: 4444,
      gpu_mode: "virgl",
      headless: true,
    };
  }
  return invoke<VmProfile>("get_vm_profile", { profileName });
}

export async function saveVmProfile(profile: VmProfile): Promise<string> {
  return invoke<string>("save_vm_profile", { profile });
}

export async function saveSnapshot(tag: string): Promise<string> {
  return invoke<string>("save_snapshot", { tag });
}

export async function loadSnapshot(tag: string): Promise<string> {
  return invoke<string>("load_snapshot", { tag });
}

export async function listApps(includeSystem = false): Promise<AppEntry[]> {
  if (!isTauri()) {
    return [
      { package: "com.android.settings", label: "Settings", version: "14" },
      { package: "org.mozilla.firefox", label: "Firefox", version: "132.0" },
    ];
  }
  return invoke<AppEntry[]>("list_apps", { includeSystem });
}

export async function launchApp(pkg: string): Promise<string> {
  return invoke<string>("launch_app", { package: pkg });
}

export async function uninstallApp(pkg: string): Promise<string> {
  return invoke<string>("uninstall_app", { package: pkg });
}

export async function installApk(path: string): Promise<string> {
  return invoke<string>("install_apk", { path });
}

export async function inspectApk(path: string): Promise<ApkMetadata> {
  return invoke<ApkMetadata>("inspect_apk", { path });
}

export async function createShortcut(
  pkg: string,
  appName: string,
  target: "desktop" | "start_menu" | "both"
): Promise<string> {
  return invoke<string>("create_shortcut", {
    package: pkg,
    appName,
    target,
  });
}

export async function startLogcat(): Promise<string> {
  return invoke<string>("start_logcat");
}

export async function stopLogcat(): Promise<string> {
  return invoke<string>("stop_logcat");
}

export async function onLogcatLine(
  handler: (line: string) => void
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen<string>("logcat-line", (event) => handler(event.payload));
}

export async function getKeymapperConfig(): Promise<KeymapperConfig> {
  if (!isTauri()) {
    return {
      enabled: true,
      profile_name: "default",
      mouse_aim_enabled: false,
      mouse_sensitivity: 1.0,
      gamepad_enabled: true,
      bindings: [],
    };
  }
  return invoke<KeymapperConfig>("get_keymapper_config");
}

export async function saveKeymapperConfig(
  config: KeymapperConfig
): Promise<string> {
  return invoke<string>("save_keymapper_config", { config });
}
