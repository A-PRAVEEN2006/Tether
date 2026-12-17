export type NavTab =
  | "library"
  | "vm"
  | "inspector"
  | "logcat"
  | "keymapper";

export interface DaemonStatus {
  daemon_connected: boolean;
  vm_running: boolean;
  adb_connected: boolean;
  message: string;
}

export interface VmProfile {
  name: string;
  cpus: number;
  memory_mb: number;
  disk_image: string;
  iso_image?: string | null;
  kernel?: string | null;
  initrd?: string | null;
  kernel_cmdline?: string | null;
  adb_port: number;
  qmp_port: number;
  gpu_mode: "virgl" | "swift_shader" | string;
  headless: boolean;
  fps_limit?: number;
}

export interface AppEntry {
  package: string;
  label: string;
  version?: string | null;
  icon?: string | null;
}

export interface ApkMetadata {
  package_name: string;
  version_name: string;
  version_code: string;
  min_sdk: string;
  target_sdk: string;
  launchable_activity?: string | null;
  permissions: string[];
  abis: string[];
  file_size_bytes: number;
}

export interface KeyBinding {
  id: string;
  key: string;
  action: string;
  x: number;
  y: number;
  description: string;
}

export interface KeymapperConfig {
  enabled: boolean;
  profile_name: string;
  mouse_aim_enabled: boolean;
  mouse_sensitivity: number;
  gamepad_enabled: boolean;
  bindings: KeyBinding[];
}

export interface ToastMessage {
  id: string;
  kind: "success" | "error" | "info";
  text: string;
}
