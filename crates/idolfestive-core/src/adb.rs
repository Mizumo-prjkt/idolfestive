use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdbConfig {
    #[serde(default)]
    pub auto_reverse_on_start: bool,
    #[serde(default = "default_adb_port")]
    pub device_port: u16,
    #[serde(default = "default_adb_port")]
    pub host_port: u16,
    #[serde(default)]
    pub preferred_serial: String,
    #[serde(default)]
    pub wireless_target: String,
    #[serde(default)]
    pub excluded_serials: Vec<String>,
}

fn default_adb_port() -> u16 {
    8080
}

impl Default for AdbConfig {
    fn default() -> Self {
        Self {
            auto_reverse_on_start: false,
            device_port: default_adb_port(),
            host_port: default_adb_port(),
            preferred_serial: String::new(),
            wireless_target: String::new(),
            excluded_serials: Vec::new(),
        }
    }
}

impl AdbConfig {
    pub fn is_excluded(&self, serial: &str) -> bool {
        let needle = serial.trim();
        !needle.is_empty() && self.excluded_serials.iter().any(|s| s.trim() == needle)
    }

    pub fn normalize_exclusions(&mut self) {
        let mut clean = Vec::with_capacity(self.excluded_serials.len());
        for s in &self.excluded_serials {
            let t = s.trim();
            if !t.is_empty() && !clean.iter().any(|existing: &String| existing == t) {
                clean.push(t.to_string());
            }
        }
        self.excluded_serials = clean;
    }

    pub fn resolve_auto_reverse_target(&self, devices: &[AdbDevice]) -> Result<String> {
        let pinned = self.preferred_serial.trim();
        if !pinned.is_empty() {
            if self.is_excluded(pinned) {
                bail!(
                    "Pinned ADB device '{}' is in excluded_serials; unpin or remove it from exclusions in ADB & Devices",
                    pinned
                );
            }
            if devices.iter().any(|d| d.serial == pinned && d.is_online()) {
                return Ok(pinned.to_string());
            }
            bail!(
                "Pinned ADB device '{}' is not online (unpin it in ADB & Devices to auto-pick another device)",
                pinned
            );
        }

        let online: Vec<&AdbDevice> = devices.iter().filter(|d| d.is_online()).collect();
        if online.is_empty() {
            bail!("No online ADB devices attached");
        }
        if let Some(dev) = online.iter().find(|d| !self.is_excluded(&d.serial)) {
            return Ok(dev.serial.clone());
        }
        bail!(
            "All {} attached ADB device(s) are excluded from auto-tunneling",
            online.len()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdbTunnelDirection {
    Reverse,
    Forward,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub usb: Option<String>,
    pub product: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<String>,
}

impl AdbDevice {
    pub fn is_online(&self) -> bool {
        self.state == "device"
    }

    pub fn display_name(&self) -> String {
        match (&self.model, &self.device) {
            (Some(m), Some(d)) => format!("{} ({})", m, d),
            (Some(m), None) => m.clone(),
            (None, Some(d)) => d.clone(),
            (None, None) => self.serial.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdbTunnelRule {
    pub direction: AdbTunnelDirection,
    pub serial: String,
    pub local_spec: String,
    pub remote_spec: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdbSnapshot {
    pub adb_available: bool,
    pub adb_version: Option<String>,
    pub active_serial: Option<String>,
    pub devices: Vec<AdbDevice>,
    pub reverse_rules: Vec<AdbTunnelRule>,
    pub forward_rules: Vec<AdbTunnelRule>,
}

fn run_adb(serial: Option<&str>, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("adb");
    if let Some(s) = serial
        && !s.trim().is_empty()
    {
        cmd.arg("-s").arg(s.trim());
    }
    cmd.args(args);

    let out = cmd
        .output()
        .with_context(|| format!("failed to execute adb {:?}", args))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        let msg = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("adb exited with {}", out.status)
        };
        bail!("{}", msg);
    }
    Ok(if !stdout.is_empty() { stdout } else { stderr })
}

pub fn parse_adb_devices_output(stdout: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("List of devices")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        let mut dev = AdbDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            usb: None,
            product: None,
            model: None,
            device: None,
            transport_id: None,
        };
        for tok in parts {
            if let Some((k, v)) = tok.split_once(':') {
                match k {
                    "usb" => dev.usb = Some(v.to_string()),
                    "product" => dev.product = Some(v.to_string()),
                    "model" => dev.model = Some(v.to_string()),
                    "device" => dev.device = Some(v.to_string()),
                    "transport_id" => dev.transport_id = Some(v.to_string()),
                    _ => {}
                }
            }
        }
        devices.push(dev);
    }
    devices
}

pub fn parse_adb_tunnel_list(
    stdout: &str,
    direction: AdbTunnelDirection,
    fallback_serial: &str,
) -> Vec<AdbTunnelRule> {
    let mut rules = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let serial = match direction {
            // `adb -s <serial> reverse --list` prints transport tag (e.g. UsbFfs) in col 0.
            AdbTunnelDirection::Reverse => fallback_serial.to_string(),
            AdbTunnelDirection::Forward => parts[0].to_string(),
        };
        rules.push(AdbTunnelRule {
            direction,
            serial,
            local_spec: parts[1].to_string(),
            remote_spec: parts[2].to_string(),
        });
    }
    rules
}

pub fn inspect_adb(selected_serial: Option<&str>) -> AdbSnapshot {
    let version = match run_adb(None, &["version"]) {
        Ok(v) => v.lines().next().map(ToOwned::to_owned),
        Err(_) => {
            return AdbSnapshot {
                adb_available: false,
                adb_version: None,
                active_serial: None,
                devices: Vec::new(),
                reverse_rules: Vec::new(),
                forward_rules: Vec::new(),
            };
        }
    };

    let devices = run_adb(None, &["devices", "-l"])
        .map(|s| parse_adb_devices_output(&s))
        .unwrap_or_default();

    let active_serial = selected_serial
        .filter(|s| !s.trim().is_empty() && devices.iter().any(|d| d.serial == *s && d.is_online()))
        .map(ToOwned::to_owned)
        .or_else(|| {
            devices
                .iter()
                .find(|d| d.is_online())
                .map(|d| d.serial.clone())
        });

    let forward_rules = run_adb(None, &["forward", "--list"])
        .map(|s| parse_adb_tunnel_list(&s, AdbTunnelDirection::Forward, ""))
        .unwrap_or_default();

    let reverse_rules = match active_serial.as_deref() {
        Some(serial) => run_adb(Some(serial), &["reverse", "--list"])
            .map(|s| parse_adb_tunnel_list(&s, AdbTunnelDirection::Reverse, serial))
            .unwrap_or_default(),
        None => Vec::new(),
    };

    AdbSnapshot {
        adb_available: true,
        adb_version: version,
        active_serial,
        devices,
        reverse_rules,
        forward_rules,
    }
}

pub fn add_reverse_rule(serial: Option<&str>, device_port: u16, host_port: u16) -> Result<()> {
    if device_port == 0 || host_port == 0 {
        bail!("ports must be between 1 and 65535");
    }
    let dev_spec = format!("tcp:{}", device_port);
    let host_spec = format!("tcp:{}", host_port);
    run_adb(serial, &["reverse", &dev_spec, &host_spec])?;
    Ok(())
}

pub fn remove_reverse_rule(serial: Option<&str>, device_spec: &str) -> Result<()> {
    run_adb(serial, &["reverse", "--remove", device_spec])?;
    Ok(())
}

pub fn clear_reverse_rules(serial: Option<&str>) -> Result<()> {
    run_adb(serial, &["reverse", "--remove-all"])?;
    Ok(())
}

pub fn add_forward_rule(serial: Option<&str>, host_port: u16, device_port: u16) -> Result<()> {
    if host_port == 0 || device_port == 0 {
        bail!("ports must be between 1 and 65535");
    }
    let host_spec = format!("tcp:{}", host_port);
    let dev_spec = format!("tcp:{}", device_port);
    run_adb(serial, &["forward", &host_spec, &dev_spec])?;
    Ok(())
}

pub fn remove_forward_rule(serial: Option<&str>, host_spec: &str) -> Result<()> {
    run_adb(serial, &["forward", "--remove", host_spec])?;
    Ok(())
}

pub fn clear_forward_rules(serial: Option<&str>) -> Result<()> {
    run_adb(serial, &["forward", "--remove-all"])?;
    Ok(())
}

pub fn adb_connect(target: &str) -> Result<String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        bail!("wireless ADB address cannot be empty (e.g. 192.168.1.50:5555)");
    }
    run_adb(None, &["connect", trimmed])
}

pub fn adb_disconnect(target: Option<&str>) -> Result<String> {
    match target.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => run_adb(None, &["disconnect", t]),
        None => run_adb(None, &["disconnect"]),
    }
}

pub fn adb_enable_tcpip(serial: Option<&str>, port: u16) -> Result<String> {
    if port == 0 {
        bail!("TCP/IP ADB port must be between 1 and 65535");
    }
    let port_str = port.to_string();
    run_adb(serial, &["tcpip", &port_str])
}

pub fn adb_install_apk(serial: Option<&str>, apk_path: &std::path::Path) -> Result<String> {
    if !apk_path.is_file() {
        bail!("APK file not found: {}", apk_path.display());
    }
    let apk_str = apk_path.to_string_lossy().to_string();
    run_adb(serial, &["install", "-r", &apk_str])
}

pub fn auto_reverse_with_config(cfg: &AdbConfig) -> Result<String> {
    let preferred = cfg.preferred_serial.trim();
    let snap = inspect_adb(if preferred.is_empty() {
        None
    } else {
        Some(preferred)
    });
    if !snap.adb_available {
        bail!("adb binary not found in PATH");
    }
    let serial = cfg.resolve_auto_reverse_target(&snap.devices)?;
    add_reverse_rule(Some(&serial), cfg.device_port, cfg.host_port)?;
    Ok(serial)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_auto_reverse_target_respecting_pin_and_exclusions() {
        let devs = vec![
            AdbDevice {
                serial: "DEV_A".into(),
                state: "device".into(),
                usb: None,
                product: None,
                model: Some("PhoneA".into()),
                device: None,
                transport_id: None,
            },
            AdbDevice {
                serial: "DEV_B".into(),
                state: "device".into(),
                usb: None,
                product: None,
                model: Some("PhoneB".into()),
                device: None,
                transport_id: None,
            },
        ];

        let mut cfg = AdbConfig::default();
        assert_eq!(cfg.resolve_auto_reverse_target(&devs).unwrap(), "DEV_A");

        cfg.excluded_serials = vec!["DEV_A".into()];
        assert_eq!(cfg.resolve_auto_reverse_target(&devs).unwrap(), "DEV_B");

        cfg.excluded_serials.push("DEV_B".into());
        assert!(cfg.resolve_auto_reverse_target(&devs).is_err());

        cfg.excluded_serials.clear();
        cfg.preferred_serial = "MISSING_PHONE".into();
        let err = cfg.resolve_auto_reverse_target(&devs).unwrap_err();
        assert!(err.to_string().contains("MISSING_PHONE"));

        cfg.preferred_serial = "DEV_B".into();
        assert_eq!(cfg.resolve_auto_reverse_target(&devs).unwrap(), "DEV_B");
    }

    #[test]
    fn parses_real_adb_devices_and_tunnel_lists() {
        let sample = "\
List of devices attached
TESTDEV001             device usb:1-6 product:aosp_testdev model:TestPhone device:testdev transport_id:3
192.0.2.42:5555        unauthorized transport_id:4
";
        let devs = parse_adb_devices_output(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].serial, "TESTDEV001");
        assert!(devs[0].is_online());
        assert_eq!(devs[0].model.as_deref(), Some("TestPhone"));
        assert_eq!(devs[0].display_name(), "TestPhone (testdev)");
        assert!(!devs[1].is_online());

        let rev = parse_adb_tunnel_list(
            "UsbFfs tcp:8080 tcp:8080\n",
            AdbTunnelDirection::Reverse,
            "TESTDEV001",
        );
        assert_eq!(rev.len(), 1);
        assert_eq!(rev[0].serial, "TESTDEV001");
        assert_eq!(rev[0].local_spec, "tcp:8080");
        assert_eq!(rev[0].remote_spec, "tcp:8080");

        let fwd = parse_adb_tunnel_list(
            "TESTDEV001 tcp:18080 tcp:8080\n",
            AdbTunnelDirection::Forward,
            "",
        );
        assert_eq!(fwd.len(), 1);
        assert_eq!(fwd[0].serial, "TESTDEV001");
        assert_eq!(fwd[0].local_spec, "tcp:18080");
        assert_eq!(fwd[0].remote_spec, "tcp:8080");
    }
}
