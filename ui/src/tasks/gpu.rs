//! The discrete GPU, as the task manager and the menu bar's readings both read it: AMD's from
//! sysfs, NVIDIA's from `nvidia-smi`.

use std::{path::PathBuf, process::Command};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub usage: f64,
    /// Its memory in use and in all, in bytes; its temperature, and its power in watts.
    pub memory: Option<(f64, f64)>,
    pub temperature: Option<f64>,
    pub power: Option<f64>,
    /// What NVIDIA's says besides: the most power it may draw, its core's and memory's clocks
    /// in MHz, its fan, its memory controller's use, its encoder's and decoder's, and its
    /// PCIe link's generation and width.
    pub power_limit: Option<f64>,
    pub clocks: Option<(f64, f64)>,
    pub fan: Option<f64>,
    pub memory_load: Option<f64>,
    pub video: Option<(f64, f64)>,
    pub pcie: Option<(u32, u32)>,
}

fn read_number(path: PathBuf) -> Option<f64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// `nvidia-smi`'s line for `NVIDIA_QUERY`.
pub fn parse_nvidia(line: &str) -> Option<Gpu> {
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    let number = |index: usize| fields.get(index).and_then(|field| field.parse::<f64>().ok());
    const MIB: f64 = 1024.0 * 1024.0;
    Some(Gpu {
        name: fields.first().filter(|name| !name.is_empty())?.to_string(),
        usage: number(1)? / 100.0,
        memory: number(2).zip(number(3)).map(|(used, total)| (used * MIB, total * MIB)),
        temperature: number(4),
        power: number(5),
        power_limit: number(6),
        clocks: number(7).zip(number(8)),
        fan: number(9).map(|percent| percent / 100.0),
        memory_load: number(10).map(|percent| percent / 100.0),
        video: number(11).zip(number(12)).map(|(encoder, decoder)| (encoder / 100.0, decoder / 100.0)),
        pcie: number(13).zip(number(14)).map(|(generation, width)| (generation as u32, width as u32)),
    })
}

const NVIDIA_QUERY: &str = "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,\
    power.limit,clocks.gr,clocks.mem,fan.speed,utilization.memory,utilization.encoder,utilization.decoder,\
    pcie.link.gen.current,pcie.link.width.current";
/// What `nvidia-smi` is asked for a line `parse_nvidia` reads: one, or with `-l SECONDS`
/// after these one every so often for as long as it runs.
pub const NVIDIA_ARGS: [&str; 2] = [NVIDIA_QUERY, "--format=csv,noheader,nounits"];

/// AMD's, from sysfs.
pub fn read_amd() -> Option<Gpu> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("card") && !name.contains('-')))
        .collect();
    cards.sort();
    cards.iter().find_map(|card| {
        let device = card.join("device");
        let usage = read_number(device.join("gpu_busy_percent"))? / 100.0;
        let memory = read_number(device.join("mem_info_vram_used")).zip(read_number(device.join("mem_info_vram_total")));
        let temperature = std::fs::read_dir(device.join("hwmon"))
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|hwmon| read_number(hwmon.path().join("temp1_input")))
            .map(|milli| milli / 1000.0);
        Some(Gpu { name: "AMD Radeon".into(), usage, memory, temperature, ..Default::default() })
    })
}

/// NVIDIA's, from one `nvidia-smi` started for it.
// shortcut: a start each reading took a fifth of what the menu bar's readings cost at rest,
// which now keep one running (`stats::Nvidia`); the task manager, read only while it is
// open, still starts one each second. Keep one running there too if that shows.
pub fn read_nvidia() -> Option<Gpu> {
    let output = Command::new("nvidia-smi").args(NVIDIA_ARGS).output().ok().filter(|output| output.status.success())?;
    parse_nvidia(String::from_utf8_lossy(&output.stdout).lines().next()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_smi_line_is_read() {
        let gpu = parse_nvidia("NVIDIA GeForce RTX 3060, 37, 1024, 12288, 51, 35.20, 285.00, 1155, 5001, 30, 13, 0, 4, 4, 16").unwrap();
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 3060");
        assert!((gpu.usage - 0.37).abs() < 1e-9);
        assert_eq!(gpu.memory, Some((1024.0 * 1048576.0, 12288.0 * 1048576.0)));
        assert_eq!((gpu.temperature, gpu.power, gpu.power_limit), (Some(51.0), Some(35.2), Some(285.0)));
        assert_eq!((gpu.clocks, gpu.fan, gpu.pcie), (Some((1155.0, 5001.0)), Some(0.3), Some((4, 16))));
        assert_eq!(gpu.video, Some((0.0, 0.04)));
        // Without a power reading, as on some cards.
        assert_eq!(parse_nvidia("Tesla, 5, 1, 2, 40, [N/A]").unwrap().power, None);
        assert!(parse_nvidia("").is_none());
    }
}
