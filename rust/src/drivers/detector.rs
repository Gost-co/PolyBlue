//! Environment probing mirroring `drivers/detector.ts`: platform kind,
//! OS release string, detected CLI tools, physical Bluetooth presence,
//! LAN addresses, diagnostic notes, and the recommended driver.

use super::{find_ci, find_mac, run_command};
use crate::json::Json;
use std::net::UdpSocket;

#[derive(Debug, Clone)]
pub struct EnvironmentProbe {
    pub platform: String,
    pub os_release: String,
    pub detected_tools: Json,
    pub has_physical_bluetooth: bool,
    pub recommended_driver: String,
    pub lan_addresses: Vec<String>,
    pub notes: Vec<String>,
}

pub fn platform_kind() -> &'static str {
    match std::env::consts::OS {
        "linux" => "linux",
        "windows" => "windows",
        "macos" => "macos",
        _ => "other",
    }
}

/// Node `process.platform` equivalent (used in the 'other' platform note).
pub fn raw_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

/// Virtual adapter platform mapping (TS: win32->windows, darwin->macos, else linux).
pub fn virtual_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        _ => "linux",
    }
}

fn command_exists(cmd: &str, args: &[&str]) -> bool {
    run_command(cmd, args, 2500).is_ok()
}

fn has_linux_hci_controller() -> bool {
    match run_command("bluetoothctl", &["list"], 2500) {
        Ok(out) => match find_ci(&out, "Controller") {
            Some(idx) => find_mac(&out[idx..]).is_some(),
            None => false,
        },
        Err(_) => false,
    }
}

fn has_windows_bluetooth_radio() -> bool {
    let out = run_command(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-PnpDevice -Class Bluetooth -Status OK -ErrorAction SilentlyContinue | Measure-Object).Count",
        ],
        3500,
    );
    match out {
        Ok(s) => s.trim().parse::<i64>().unwrap_or(0) > 0,
        Err(_) => false,
    }
}

fn has_mac_bluetooth_controller() -> bool {
    match run_command("system_profiler", &["SPBluetoothDataType", "-json"], 3500) {
        Ok(out) => out.contains("controller_properties") || out.contains("device_connected"),
        Err(_) => false,
    }
}

/// Non-internal IPv4 LAN addresses. std has no interface enumeration, so we
/// ask the kernel which local address it would use for outbound traffic.
pub fn lan_addresses() -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for target in ["8.8.8.8:80", "10.255.255.1:80", "192.168.0.1:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    let ip = addr.ip();
                    if !ip.is_loopback() {
                        let s = ip.to_string();
                        if !result.contains(&s) {
                            result.push(s);
                        }
                    }
                }
            }
        }
    }
    result
}

fn os_release_string() -> String {
    let os_type = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows_NT",
        other => other,
    };
    let release = match std::env::consts::OS {
        "linux" => std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        "macos" => run_command("sysctl", &["-n", "kern.osrelease"], 2000)
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        "windows" => run_command("cmd", &["/c", "ver"], 2000)
            .map(|out| {
                out.trim()
                    .trim_start_matches(|c| c != '[')
                    .trim_start_matches('[')
                    .trim_end_matches(|c| c != ']')
                    .trim_end_matches(']')
                    .to_string()
            })
            .unwrap_or_default(),
        _ => String::new(),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    };
    format!("{} {} ({})", os_type, release, arch)
}

fn tools_obj(entries: &[(&str, bool)]) -> Json {
    let mut o = Json::new_obj();
    for (name, present) in entries {
        o.obj_set(*name, Json::Bool(*present));
    }
    o
}

pub fn probe_environment() -> EnvironmentProbe {
    let platform = platform_kind().to_string();
    let mut notes: Vec<String> = Vec::new();
    let mut detected_tools = Json::new_obj();
    let mut has_physical_bluetooth = false;

    match platform.as_str() {
        "linux" => {
            let (bluetoothctl, pactl, pw_cli, busctl) = std::thread::scope(|s| {
                let a = s.spawn(|| command_exists("bluetoothctl", &["--version"]));
                let b = s.spawn(|| command_exists("pactl", &["--version"]));
                let c = s.spawn(|| command_exists("pw-cli", &["--version"]));
                let d = s.spawn(|| command_exists("busctl", &["--version"]));
                (
                    a.join().unwrap_or(false),
                    b.join().unwrap_or(false),
                    c.join().unwrap_or(false),
                    d.join().unwrap_or(false),
                )
            });
            detected_tools = tools_obj(&[
                ("bluetoothctl", bluetoothctl),
                ("pactl", pactl),
                ("pw-cli", pw_cli),
                ("busctl", busctl),
            ]);

            if bluetoothctl {
                has_physical_bluetooth = has_linux_hci_controller();
            }
            if !has_physical_bluetooth {
                notes.push(
                    "No active BlueZ HCI controller detected on this host. Running Virtual Radio Lab automatically; plug in a Bluetooth 5.x adapter and install bluez + pipewire-pulse for native hardware control.".to_string(),
                );
            } else if pw_cli {
                notes.push(
                    "Detected BlueZ HCI controller with PipeWire audio routing and per-sink latency offset support.".to_string(),
                );
            } else {
                notes.push(
                    "Detected BlueZ HCI controller with PulseAudio combined-sink routing.".to_string(),
                );
            }
        }
        "windows" => {
            let powershell = command_exists(
                "powershell.exe",
                &["-NoProfile", "-Command", "$PSVersionTable.PSVersion.ToString()"],
            );
            detected_tools = tools_obj(&[("powershell", powershell)]);
            if powershell {
                has_physical_bluetooth = has_windows_bluetooth_radio();
            }
            if !has_physical_bluetooth {
                notes.push("No active Windows Bluetooth radio detected. Using Virtual Radio Lab fallback.".to_string());
            } else {
                notes.push(
                    "Detected Windows Bluetooth radio with WinRT device management and WASAPI multi-endpoint bridge.".to_string(),
                );
            }
        }
        "macos" => {
            let (sys_profiler, blueutil, swift) = std::thread::scope(|s| {
                let a = s.spawn(|| command_exists("system_profiler", &["-listDataTypes"]));
                let b = s.spawn(|| command_exists("blueutil", &["--version"]));
                let c = s.spawn(|| command_exists("swift", &["--version"]));
                (
                    a.join().unwrap_or(false),
                    b.join().unwrap_or(false),
                    c.join().unwrap_or(false),
                )
            });
            detected_tools = tools_obj(&[
                ("system_profiler", sys_profiler),
                ("blueutil", blueutil),
                ("swift", swift),
            ]);
            if sys_profiler {
                has_physical_bluetooth = has_mac_bluetooth_controller();
            }
            if !has_physical_bluetooth {
                notes.push(
                    "No active macOS Bluetooth controller detected. Using Virtual Radio Lab fallback.".to_string(),
                );
            } else {
                notes.push(
                    "Detected macOS Bluetooth controller with CoreAudio Multi-Output Aggregate Device drift compensation.".to_string(),
                );
            }
        }
        _ => {
            notes.push(format!(
                "Platform \"{}\" detected; using Virtual Radio Lab with browser Web Bluetooth bridge.",
                raw_platform()
            ));
        }
    }

    let mut recommended_driver = "virtual".to_string();
    if has_physical_bluetooth && matches!(platform.as_str(), "linux" | "windows" | "macos") {
        recommended_driver = platform.clone();
    }

    EnvironmentProbe {
        platform,
        os_release: os_release_string(),
        detected_tools,
        has_physical_bluetooth,
        recommended_driver,
        lan_addresses: lan_addresses(),
        notes,
    }
}
