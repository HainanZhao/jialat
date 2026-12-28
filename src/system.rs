use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub fn info() -> Result<Value> {
    Ok(
        json!({"platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,
    "parallelism":std::thread::available_parallelism()?.get()}),
    )
}

pub fn disk(root: &Path) -> Result<Value> {
    let stats = fs2::statvfs(root.canonicalize()?)?;
    Ok(json!({"totalBytes":i64::try_from(stats.total_space())?,
        "freeBytes":i64::try_from(stats.free_space())?,
        "availableBytes":i64::try_from(stats.available_space())?}))
}

fn sensor(path: &Path) -> Result<f64> {
    let raw = fs::read_to_string(path)?;
    let n = raw
        .trim()
        .parse::<i32>()
        .context("expected integer millidegrees Celsius")?;
    Ok(f64::from(n) / 1000.0)
}
fn cpu_sensors(root: &Path) -> Vec<f64> {
    let mut paths = vec![];
    for device in fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = device.path();
        let Ok(chip) = fs::read_to_string(dir.join("name")) else {
            continue;
        };
        if !matches!(
            chip.trim(),
            "coretemp" | "k10temp" | "zenpower" | "cpu_thermal"
        ) {
            continue;
        }
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .and_then(|n| {
                    n.strip_prefix("temp")?
                        .strip_suffix("_input")?
                        .parse::<u32>()
                        .ok()
                })
                .is_some()
            {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    paths.iter().filter_map(|path| sensor(path).ok()).collect()
}

pub fn temperature(file: Option<&Path>) -> Result<Value> {
    let (values, source) = if let Some(path) = file {
        (vec![sensor(path)?], "file")
    } else if cfg!(target_os = "linux") {
        (cpu_sensors(Path::new("/sys/class/hwmon")), "hwmon")
    } else {
        (vec![], "unavailable")
    };
    Ok(json!({"available":!values.is_empty(),"celsius":values,
        "source":if values.is_empty(){"unavailable"}else{source}}))
}

pub fn memory() -> Result<Value> {
    let mut system = sysinfo::System::new()?;
    system.refresh_memory();
    anyhow::ensure!(system.total_memory() > 0, "memory telemetry unavailable");
    Ok(json!({"totalBytes":i64::try_from(system.total_memory())?,
        "availableBytes":i64::try_from(system.available_memory())?,
        "usedBytes":i64::try_from(system.used_memory())?}))
}
pub fn uptime() -> Result<Value> {
    Ok(json!(i64::try_from(sysinfo::System::uptime()?)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hwmon_uses_cpu_devices_and_skips_unreadable_sensors() -> Result<()> {
        let root = std::env::temp_dir().join(format!("jia-hwmon-{}", std::process::id()));
        fs::create_dir(&root)?;
        for (device, name) in [
            ("hwmon0", "coretemp"),
            ("hwmon1", "gpu"),
            ("hwmon2", "k10temp"),
        ] {
            let dir = root.join(device);
            fs::create_dir(&dir)?;
            fs::write(dir.join("name"), format!("{name}\n"))?;
            fs::write(dir.join("temp1_input"), "41750\n")?;
            fs::write(dir.join("temp1_max"), "99000")?;
            fs::write(dir.join("temp2_input"), "invalid")?;
        }
        fs::write(root.join("hwmon0/temp3_input"), "0")?;
        let values = cpu_sensors(&root);
        fs::remove_dir_all(&root)?;
        assert_eq!(values, [41.75, 0.0, 41.75]);
        assert_eq!(cpu_sensors(&root), Vec::<f64>::new());
        Ok(())
    }
}
